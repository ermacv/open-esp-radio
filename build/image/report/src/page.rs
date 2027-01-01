//! The record as one self-contained page (`report.html`): what calls for
//! attention first ([`crate::attention`]), the gates and their verdicts, then memory, stacks, harts and interrupts,
//! stretches, placement, copies and indirect calls, futures and the large
//! values their polls copy, panic sites and the build's steps, each chart beside its table.
//!
//! The page is rendered from the record alone. It has no script, loads
//! nothing, draws its charts as inline SVG on the host (each mark's value
//! is its `<title>`, the browser's own hover) and follows the system's
//! light or dark setting. A name is shortened for the eye and whole under a
//! hover or a touch ([`hint`]), and no table is wider than a telephone
//! ([`Table`]). The page decides nothing: what it calls a warning, the record
//! holds as a report.

use crate::futures::{Reading, VALUE_BYTES};
use crate::harts::CoreStack;
use crate::interrupts::{Depth, Guard, InterruptStack};
use crate::memory::{Memory, SectionClass};
use crate::stack::RootProfile;
use crate::{Analyzed, CheckedElf, Finding, Part, Pass, Report, StackReport, Verdict};

mod attention;
mod copies;
mod hot;
mod line;
mod panics;
mod table;
mod tree;

pub use attention::calls;
pub use line::{Value, line};
pub use table::{Cell, Column, Table};
pub use tree::{Branch, tree};

/// The page's file name, beside the record.
pub const FILE: &str = "report.html";

/// A bar's full width in the SVG's own units.
const WIDTH: u64 = 400;

/// `text` with the five characters HTML gives meaning escaped.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// The type that a method's name begins with, `<T as Trait>` or `<T>`, and what follows it; none
/// for a name that begins otherwise.
fn of_type(name: &str) -> Option<(&str, &str)> {
    let inner = name.strip_prefix('<')?;
    let mut depth: usize = 0;
    let mut trait_at = None;
    let mut before = ' ';
    for (at, c) in inner.char_indices() {
        match c {
            '<' => depth = depth.saturating_add(1),
            // The arrow of a function's type closes nothing.
            '>' if before == '-' => {}
            '>' if depth == 0 => {
                let (inside, rest) = inner.split_at_checked(at)?;
                let named = trait_at.and_then(|at| inside.get(..at)).unwrap_or(inside);
                return Some((named, rest.strip_prefix('>')?));
            }
            '>' => depth = depth.saturating_sub(1),
            ' ' if depth == 0 && trait_at.is_none() => {
                trait_at = inner
                    .get(at..)
                    .is_some_and(|rest| rest.starts_with(" as "))
                    .then_some(at);
            }
            _ => {}
        }
        before = c;
    }
    None
}

/// A symbol's name for the eye: a method by its type, generic arguments folded to `<…>`, the
/// tree's crate prefixes dropped, and at most `width` characters, of which the last parts of the
/// path stay.
pub fn short(name: &str, width: usize) -> String {
    let method = of_type(name).map(|(of, rest)| format!("{of}{rest}"));
    let name = method.as_deref().unwrap_or(name);
    let mut out = String::new();
    let mut depth: usize = 0;
    let mut before = ' ';
    for c in name.chars() {
        match c {
            '<' => {
                if depth == 0 {
                    out.push_str("<…");
                }
                depth = depth.saturating_add(1);
            }
            // The arrow of a function's type closes nothing.
            '>' if before == '-' && depth > 0 => {}
            '>' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    out.push('>');
                }
            }
            c if depth == 0 => out.push(c),
            _ => {}
        }
        before = c;
    }
    let out = out
        .replace("oer_hil_probes_", "probe::")
        .replace("oer_soc_espressif_", "")
        .replace("oer_", "");
    if out.chars().count() <= width {
        return out;
    }
    // The end tells more than the way to it: the first parts of the path go.
    let room = width.saturating_sub(1);
    let tail = out
        .match_indices("::")
        .filter_map(|(at, parts)| out.get(at.checked_add(parts.len())?..))
        .find(|tail| tail.chars().count() <= room);
    match tail {
        Some(tail) => format!("…{tail}"),
        None => {
            let mut cut: String = out.chars().take(room).collect();
            cut.push('…');
            cut
        }
    }
}

/// `eye`, and `whole` under a hover, a touch or the keyboard's focus; `eye` alone where that is all.
pub fn hint(eye: &str, whole: &str) -> String {
    if eye == whole {
        return escape(eye);
    }
    format!(
        "<span class=\"hint\" tabindex=\"0\">{}<span>{}</span></span>",
        escape(eye),
        escape(whole)
    )
}

/// `name` shortened, whole in its [`hint`].
pub fn named(name: &str, width: usize) -> String {
    hint(&short(name, width), name)
}

/// `value` with its thousands apart, as the reports print them.
pub fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (at, c) in digits.chars().enumerate() {
        if at > 0 && digits.len().saturating_sub(at) % 3 == 0 {
            out.push('\u{202f}');
        }
        out.push(c);
    }
    out
}

/// `bytes` in KiB with one decimal.
pub fn kib(bytes: u64) -> String {
    let tenths = bytes.saturating_mul(10) / 1024;
    format!("{}.{} KB", tenths / 10, tenths % 10)
}

/// `part` of `whole` in whole per cent.
fn percent(part: u64, whole: u64) -> u64 {
    part.saturating_mul(100).checked_div(whole).unwrap_or(0)
}

/// `value`'s length on a bar of [`WIDTH`] whose end is `most`; a value
/// above zero is at least one unit.
fn length(value: u64, most: u64) -> u64 {
    match value.saturating_mul(WIDTH).checked_div(most) {
        Some(length) if value > 0 => length.max(1),
        _ => 0,
    }
}

/// One bar: `value` against `most`, its hover `tip`.
fn bar(value: u64, most: u64, class: &str, tip: &str) -> String {
    format!(
        "<svg viewBox=\"0 0 {WIDTH} 14\" class=\"bar\" role=\"img\" aria-label=\"{tip}\"><rect class=\"mark {class}\" x=\"0\" y=\"1\" width=\"{}\" height=\"12\" rx=\"3\"><title>{tip}</title></rect></svg>",
        length(value, most),
        tip = escape(tip),
    )
}

/// A table of bars: each row's label (HTML), value and hover; the value
/// printed beside its bar.
pub fn bars(rows: &[(String, u64, String)], unit: &str) -> String {
    let most = rows.iter().map(|(_, value, _)| *value).max().unwrap_or(0);
    let mut out = String::from("<table class=\"bars\"><tbody>");
    for (label, value, tip) in rows {
        out.push_str(&format!(
            "<tr><th>{label}</th><td>{}</td><td class=\"n\">{}</td></tr>",
            bar(
                *value,
                most,
                "s1",
                &format!("{tip}: {} {unit}", grouped(*value))
            ),
            grouped(*value),
        ));
    }
    out.push_str("</tbody></table>");
    out
}

/// A tile: a figure and what it counts; `state` colours the figure.
pub fn tile(figure: &str, label: &str, state: &str) -> String {
    format!(
        "<div class=\"tile\"><div class=\"v {state}\">{}</div><div class=\"l\">{}</div></div>",
        escape(figure),
        escape(label)
    )
}

pub(crate) const STYLE: &str = "\
:root{color-scheme:light dark;--surface:#fff;--panel:#f6f6f4;--line:#e3e3df;--text:#191919;--text2:#666;--s1:#257de0;--s2:#f47230;--s3:#00b894;--s4:#f2a600;--s5:#8a63d2;--free:#e9e9e6;--track:#d9dde3;--good:#1a7f37;--warn:#9a6700;--bad:#b3261e}\
@media (prefers-color-scheme:dark){:root{--surface:#191919;--panel:#222;--line:#333;--text:#efefef;--text2:#9c9c9c;--s1:#338ced;--s2:#e76624;--s3:#00a888;--s4:#d28e05;--s5:#9d7be0;--free:#2c2c2c;--track:#3a4048;--good:#3fb950;--warn:#d29922;--bad:#f47067}}\
*{box-sizing:border-box}body{margin:0;overflow-wrap:break-word;background:var(--surface);color:var(--text);font:14px/1.45 system-ui,sans-serif}\
main{position:relative;max-width:1080px;margin:0 auto;padding:28px 24px 60px}\
h1{font-size:22px;margin:0 0 2px}h2{font-size:16px;margin:36px 0 10px;padding-top:14px;border-top:1px solid var(--line)}\
h3{font-size:13px;margin:18px 0 6px;color:var(--text2);font-weight:600;text-transform:uppercase;letter-spacing:.04em}\
.meta,small{color:var(--text2)}.meta{font-size:13px}code{font:12px ui-monospace,monospace}\
.tiles{display:grid;grid-template-columns:repeat(auto-fit,minmax(150px,1fr));gap:10px;margin:16px 0}\
.tile{background:var(--panel);border-radius:8px;padding:12px 14px}.tile .v{font-size:22px;font-weight:650;font-variant-numeric:tabular-nums}.tile .l{color:var(--text2);font-size:12px;margin-top:2px}\
.good{color:var(--good)}.warn{color:var(--warn)}.bad{color:var(--bad)}\
table{border-collapse:collapse;width:100%}th,td{text-align:left;padding:5px 8px;border-bottom:1px solid var(--line);vertical-align:middle;font-weight:400}\
thead th{color:var(--text2);font-size:12px;font-weight:600}.n{text-align:right;font-variant-numeric:tabular-nums;white-space:nowrap}thead th.n{white-space:normal}.long{overflow-wrap:anywhere;min-width:150px}.whole{white-space:nowrap}\
table.bars th{width:38%;overflow-wrap:anywhere}svg.bar{display:block;width:100%;height:auto;min-width:120px}\
.mark.s1{fill:var(--s1)}.mark.s2{fill:var(--s2)}.mark.s3{fill:var(--s3)}.mark.s4{fill:var(--s4)}.mark.s5{fill:var(--s5)}.mark.free{fill:var(--free)}.mark.track{fill:var(--track)}.mark:hover{opacity:.8}\
.legend{display:flex;gap:16px;flex-wrap:wrap;font-size:12px;color:var(--text2);margin:6px 0 10px}.legend i{display:inline-block;width:10px;height:10px;border-radius:2px;margin-right:5px;vertical-align:-1px}\
.note{background:var(--panel);border-left:3px solid var(--warn);padding:8px 12px;border-radius:4px;margin:10px 0;font-size:13px}\
.two{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:28px}@media (max-width:800px){.two{grid-template-columns:minmax(0,1fr)}}\
svg.line{display:block;width:100%;min-width:160px}svg.line polyline{fill:none;stroke:var(--s1);stroke-width:1.5}svg.line circle{fill:var(--s1)}svg.line circle.bad{fill:var(--bad)}svg.line circle.good{fill:var(--good)}svg.line .anew{stroke:var(--text2);stroke-dasharray:3 3}.tree{margin:8px 0 14px}.tree details,.tree .leaf{margin-left:14px}.tree>details,.tree>.leaf{margin-left:0}.tree summary{margin:0;color:inherit}.tree .leaf{padding-left:14px}.tree .leaf .row{width:calc(100% - 6px)}.tree.beside .row{grid-template-columns:minmax(0,1fr) minmax(40px,240px) 64px 76px 64px}.tree .row{display:inline-grid;grid-template-columns:minmax(0,1fr) minmax(40px,240px) 64px 76px;gap:8px;align-items:center;width:calc(100% - 20px);padding:2px 0;border-bottom:1px solid var(--line)}.tree .row>span:first-child{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.tree i{display:flex;height:12px;background:var(--free);border-radius:2px;overflow:hidden}.tree u.s1{background:var(--s1)}.tree u.s2{background:var(--s2)}.tree u.s3{background:var(--s3)}.tree u.s4{background:var(--s4)}.tree u.s5{background:var(--s5)}.tree u.free{background:var(--text2)}.tree u.under{opacity:.4}\
summary{cursor:pointer;margin:10px 0;color:var(--text2)}a{color:var(--s1)}\
.hint{border-bottom:1px dotted var(--text2);cursor:help}.hint>span{display:none}.hint:hover>span,.hint:focus>span{display:block;position:absolute;z-index:1;left:16px;right:16px;margin-top:2px;padding:8px 10px;background:var(--panel);color:var(--text);border:1px solid var(--text2);border-radius:6px;font:12px/1.5 ui-monospace,monospace;text-align:left;text-transform:none;letter-spacing:0;white-space:normal;overflow-wrap:anywhere}\
ul.calls{list-style:none;margin:0;padding:0}ul.calls li{border-left:3px solid var(--line);margin:8px 0;padding:1px 0 1px 10px}ul.calls li.bad{border-color:var(--bad)}ul.calls li.warn{border-color:var(--warn)}ul.calls small{display:block;overflow-wrap:anywhere}\
.narrow{display:none}@media (max-width:640px){.narrow{display:block}main{padding:18px 16px 48px}table.rows,table.rows tbody,table.rows tr,table.rows td{display:block}table.rows thead{display:none}\
table.rows tr{border:1px solid var(--line);border-radius:8px;margin:0 0 10px;padding:6px 10px}table.rows td{border:0;padding:3px 0;min-height:1.45em;text-align:left;white-space:normal;overflow-wrap:anywhere}\
table.rows td[data-head]{padding-left:42%}table.rows td:empty,table.rows tr.held{display:none}table.rows td[data-head]::before{content:attr(data-head);float:left;width:68%;margin-left:-72.4%;color:var(--text2);font-size:12px;overflow-wrap:break-word}\
table.bars,table.bars tbody{display:block}table.bars tr{display:grid;grid-template-columns:minmax(0,1fr) auto;border-bottom:1px solid var(--line);padding:5px 0}table.bars th{grid-column:1/-1;width:auto;border:0;padding:0 0 2px}table.bars td{border:0;padding:0 0 0 8px}table.bars td:first-of-type{padding:0}}\
";

/// A page of `title`, whose heading is followed by `meta` and `body` (both HTML).
pub fn document(title: &str, heading: &str, meta: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title><style>{STYLE}</style></head><body><main>\
         <h1>{}</h1><div class=\"meta\">{meta}</div>{body}</main></body></html>\n",
        escape(title),
        escape(heading),
    )
}

/// One bar of the parts of a whole: each part's value, class and name, against `most`, whose
/// hovers say `unit`.
pub fn stacked(parts: &[(u64, &str, &str)], most: u64, unit: &str) -> String {
    let mut out = format!("<svg viewBox=\"0 0 {WIDTH} 14\" class=\"bar\" role=\"img\">");
    let mut x: u64 = 0;
    for (value, class, name) in parts {
        let width = length(*value, most).min(WIDTH.saturating_sub(x));
        if width == 0 {
            continue;
        }
        out.push_str(&format!(
            "<rect class=\"mark {class}\" x=\"{x}\" y=\"1\" width=\"{width}\" height=\"12\"><title>{}: {} {}</title></rect>",
            escape(name),
            grouped(*value),
            escape(unit),
        ));
        x = x.saturating_add(width);
    }
    out.push_str("</svg>");
    out
}

/// What the colours of [`stacked`]'s parts mean: each class and its name.
pub fn legend(parts: &[(&str, &str)]) -> String {
    let mut out = String::from("<div class=\"legend\">");
    for (class, name) in parts {
        out.push_str(&format!(
            "<span><i style=\"background:var(--{class})\"></i>{}</span>",
            escape(name)
        ));
    }
    out.push_str("</div>");
    out
}

/// The page of `report`.
pub fn render(report: &Report) -> String {
    let provenance = &report.provenance;
    let meta = format!(
        "{} · profile {} · commit <code>{}</code>{}{} · {}",
        escape(&provenance.chip),
        escape(&provenance.profile),
        escape(provenance.commit.get(..12).unwrap_or(&provenance.commit)),
        if provenance.dirty { " (dirty)" } else { "" },
        provenance
            .layout_seed
            .map(|seed| format!(" · layout {seed}"))
            .unwrap_or_default(),
        escape(provenance.rustc.lines().next().unwrap_or("")),
    );
    let mut out = String::new();
    let analyzed = &report.analysis;
    out.push_str(&calls(&crate::attention::of(report)));
    gates(&mut out, analyzed);
    tiles(&mut out, report, analyzed);
    memory(&mut out, report, analyzed);
    stacks(&mut out, report, analyzed);
    interrupts(&mut out, analyzed);
    stretches(&mut out, analyzed);
    placement(&mut out, analyzed);
    copies_and_sites(&mut out, analyzed);
    functions(&mut out, analyzed);
    futures(&mut out, analyzed);
    panics::section(&mut out, analyzed);
    warnings(&mut out, analyzed);
    steps(&mut out, report);
    document(
        &format!("{}: image report", provenance.package),
        &provenance.package,
        &meta,
        &out,
    )
}

fn gates(out: &mut String, analyzed: &Analyzed) {
    out.push_str("<h2 id=\"gates\">Gates</h2>");
    let mut table = Table::new([
        ("ELF", Column::Text),
        ("check", Column::Text),
        ("verdict", Column::Text),
        ("why", Column::Text),
    ]);
    let mut held = Vec::new();
    for gate in &analyzed.gates {
        let row = match &gate.verdict {
            Verdict::Passed(Pass::Holds) => {
                held.push(format!("{} {}", gate.elf.name(), gate.check));
                "held"
            }
            _ => "",
        };
        let (state, verdict, why) = match &gate.verdict {
            Verdict::Passed(Pass::Holds) => ("good", "passed", String::new()),
            Verdict::Passed(Pass::NotApplicable(reason)) => ("", "not applicable", reason.clone()),
            Verdict::Refused(finding) => ("bad", "refused", finding_text(finding)),
            Verdict::ReportOnly(finding) => ("warn", "report only", finding_text(finding)),
        };
        let why = match why.as_str() {
            "" => String::new(),
            why => format!("<small>{}</small>", escape(why)),
        };
        table.row_in(
            row,
            [
                gate.elf.name().into(),
                escape(&gate.check).into(),
                Cell::of(format!("<b>{verdict}</b>")).state(state),
                why.into(),
            ],
        );
    }
    out.push_str(&table.html());
    // A narrow screen has these in the place of their rows.
    if !held.is_empty() {
        out.push_str(&format!(
            "<details class=\"narrow\"><summary class=\"good\">{} of {} checks passed</summary>{}</details>",
            held.len(),
            analyzed.gates.len(),
            escape(&held.join(", "))
        ));
    }
}

pub(crate) fn finding_text(finding: &Finding) -> String {
    match finding {
        Finding::Failed(why) => why.clone(),
        Finding::MissingContract(why) => format!("missing contract: {why}"),
    }
}

/// The analysis' parts of one kind.
fn parts<'a, T>(analyzed: &'a Analyzed, pick: impl Fn(&'a Part) -> Option<T>) -> Vec<T> {
    analyzed.parts.iter().filter_map(pick).collect()
}

fn interrupt_stack(analyzed: &Analyzed) -> Option<&InterruptStack> {
    analyzed.parts.iter().find_map(|part| match part {
        Part::InterruptStack { stack } => Some(stack.as_ref()),
        _ => None,
    })
}

fn tiles(out: &mut String, report: &Report, analyzed: &Analyzed) {
    out.push_str("<div class=\"tiles\">");
    let gates = analyzed.gates.len();
    let refused = analyzed
        .gates
        .iter()
        .filter(|gate| matches!(gate.verdict, Verdict::Refused(_)))
        .count();
    let report_only = analyzed
        .gates
        .iter()
        .filter(|gate| matches!(gate.verdict, Verdict::ReportOnly(_)))
        .count();
    let state = if refused > 0 {
        "bad"
    } else if report_only > 0 {
        "warn"
    } else {
        "good"
    };
    out.push_str(&tile(
        &format!(
            "{} of {gates}",
            gates.saturating_sub(refused).saturating_sub(report_only)
        ),
        &format!("gates passed ({refused} refused, {report_only} report only)"),
        state,
    ));
    for cores in parts(analyzed, |part| match part {
        Part::Cores { cores } => Some(cores),
        _ => None,
    }) {
        let used = cores
            .cores
            .iter()
            .filter(|core| !matches!(core.task, CoreStack::Unused))
            .count();
        out.push_str(&tile(
            &format!("{used} of {}", cores.cores.len()),
            "harts used",
            "",
        ));
    }
    if let Some(bytes) = report.memory.image_files.get("application.bin") {
        out.push_str(&tile(&kib(*bytes), "application image", ""));
    }
    if let Some(data) = interrupt_stack(analyzed).and_then(|stack| stack.data.as_ref()) {
        let free = data.sram_usable.saturating_sub(data.sram_placed);
        out.push_str(&tile(
            &format!("{} %", percent(free, data.sram_usable)),
            &format!("SRAM free ({})", kib(free)),
            "",
        ));
    }
    for (elf, panics) in parts(analyzed, |part| match part {
        Part::Panics { elf, panics } => Some((*elf, panics)),
        _ => None,
    }) {
        let sites = panics
            .layers
            .iter()
            .fold(0_usize, |sum, layer| sum.saturating_add(layer.sites));
        out.push_str(&tile(
            &grouped(u64::try_from(sites).unwrap_or(u64::MAX)),
            &format!(
                "panic sites of our layers the {} roots reach",
                match elf {
                    CheckedElf::Runtime => "runtime's",
                    CheckedElf::Bootstrap => "bootstrap's",
                }
            ),
            if sites == 0 { "good" } else { "warn" },
        ));
    }
    out.push_str("</div>");
}

/// A section's kind on the page.
fn kind(class: SectionClass, name: &str) -> (&'static str, &'static str) {
    if name.contains("stack") {
        return ("stacks", "s4");
    }
    match class {
        SectionClass::Code => ("code", "s1"),
        SectionClass::ReadOnly => ("read-only", "s2"),
        SectionClass::Writable => ("data", "s3"),
        SectionClass::Filler => ("filler", "free"),
    }
}

const KINDS: [(&str, &str); 4] = [
    ("code", "s1"),
    ("read-only", "s2"),
    ("data", "s3"),
    ("stacks", "s4"),
];

fn memory(out: &mut String, report: &Report, analyzed: &Analyzed) {
    let Some(runtime) = report.memory.elfs.get("runtime") else {
        return;
    };
    out.push_str("<h2 id=\"memory\">Memory</h2><div class=\"legend\">");
    for (name, class) in KINDS {
        out.push_str(&format!(
            "<span><i class=\"mark {class}\" style=\"background:var(--{class})\"></i>{name}</span>"
        ));
    }
    out.push_str("<span><i style=\"background:var(--free)\"></i>free</span></div>");
    let usable = interrupt_stack(analyzed)
        .and_then(|stack| stack.data.as_ref())
        .map(|data| data.sram_usable);
    let mut table = Table::new([
        ("memory", Column::Text),
        ("by kind", Column::Text),
        ("code", Column::Number),
        ("read-only", Column::Number),
        ("data", Column::Number),
        ("stacks", Column::Number),
        ("used", Column::Number),
    ]);
    for (memory, label) in [
        (Memory::Sram, "SRAM"),
        (Memory::Psram, "PSRAM"),
        (Memory::Flash, "flash"),
    ] {
        let mut by_kind = [0_u64; 4];
        for (name, section) in &runtime.sections {
            if section.memory != memory || section.class == SectionClass::Filler {
                continue;
            }
            let (kind, _) = kind(section.class, name);
            if let Some(slot) = KINDS
                .iter()
                .position(|(known, _)| *known == kind)
                .and_then(|at| by_kind.get_mut(at))
            {
                *slot = slot.saturating_add(section.bytes);
            }
        }
        let used = by_kind
            .iter()
            .fold(0_u64, |sum, bytes| sum.saturating_add(*bytes));
        if used == 0 {
            continue;
        }
        let whole = match (memory, usable) {
            (Memory::Sram, Some(usable)) => usable.max(used),
            _ => used,
        };
        let mut svg = format!(
            "<svg viewBox=\"0 0 {WIDTH} 22\" class=\"bar\" role=\"img\" aria-label=\"{label} by kind\">"
        );
        let mut x: u64 = 0;
        for ((name, class), bytes) in KINDS.iter().zip(by_kind) {
            let width = length(bytes, whole);
            if width == 0 {
                continue;
            }
            svg.push_str(&format!("<rect class=\"mark {class}\" x=\"{x}\" y=\"0\" width=\"{width}\" height=\"22\" rx=\"2\"><title>{name}: {} bytes ({} %)</title></rect>",
                grouped(bytes),
                percent(bytes, whole),
            ));
            x = x.saturating_add(width);
        }
        if whole > used {
            let free = whole.saturating_sub(used);
            svg.push_str(&format!("<rect class=\"mark free\" x=\"{x}\" y=\"0\" width=\"{}\" height=\"22\" rx=\"2\"><title>free: {} bytes ({} %)</title></rect>",
                WIDTH.saturating_sub(x),
                grouped(free),
                percent(free, whole),
            ));
        }
        svg.push_str("</svg>");
        let scale = if whole > used {
            format!("{} usable", kib(whole))
        } else {
            "scale: used".to_owned()
        };
        let [code, read_only, data, stacks] = by_kind.map(|bytes| Cell::of(grouped(bytes)));
        table.row([
            format!("<b>{label}</b><br><small>{scale}</small>").into(),
            svg.into(),
            code,
            read_only,
            data,
            stacks,
            kib(used).into(),
        ]);
    }
    out.push_str(&table.html());
    out.push_str("<h3>Largest sections</h3>");
    let mut table = Table::new([
        ("section", Column::Name),
        ("memory", Column::Text),
        ("kind", Column::Text),
        ("bytes", Column::Number),
    ]);
    let mut sections: Vec<(&String, &crate::memory::Section)> = runtime
        .sections
        .iter()
        .filter(|(_, section)| section.class != SectionClass::Filler)
        .collect();
    sections.sort_by(|a, b| b.1.bytes.cmp(&a.1.bytes).then(a.0.cmp(b.0)));
    for (name, section) in sections.iter().take(12) {
        let memory = match section.memory {
            Memory::Sram => "SRAM",
            Memory::Psram => "PSRAM",
            Memory::Flash => "flash",
        };
        table.row([
            format!("<code>{}</code>", escape(name)).into(),
            memory.into(),
            kind(section.class, name).0.into(),
            grouped(section.bytes).into(),
        ]);
    }
    out.push_str(&table.html());
}

fn depth(depth: Depth) -> (u64, &'static str) {
    match depth {
        Depth::Bound(bytes) => (bytes, ""),
        Depth::Partial(bytes) => (bytes, " + ?"),
    }
}

fn stacks(out: &mut String, report: &Report, analyzed: &Analyzed) {
    let Some(runtime) = report.memory.elfs.get("runtime") else {
        return;
    };
    out.push_str("<h2 id=\"stacks\">Stacks</h2>");
    let mut table = Table::new([
        ("stack", Column::Name),
        ("bound inside what is allocated", Column::Text),
        ("bound", Column::Number),
        ("allocated", Column::Number),
        ("largest frame", Column::Number),
    ]);
    let most = runtime
        .allocated_stacks
        .values()
        .chain(runtime.bounds.values().map(|bound| &bound.bytes))
        .copied()
        .max()
        .unwrap_or(0);
    for (name, bound) in runtime
        .bounds
        .iter()
        .filter(|(name, _)| !name.contains(" level "))
    {
        let allocated = runtime.allocated_stacks.get(name).copied();
        let mut svg = format!(
            "<svg viewBox=\"0 0 {WIDTH} 18\" class=\"bar\" role=\"img\" aria-label=\"{}\">",
            escape(name)
        );
        if let Some(allocated) = allocated {
            svg.push_str(&format!("<rect class=\"mark track\" x=\"0\" y=\"3\" width=\"{}\" height=\"12\" rx=\"3\"><title>allocated: {} bytes</title></rect>",
                length(allocated, most),
                grouped(allocated)
            ));
        }
        let proven = if bound.complete {
            "proven bound"
        } else {
            "partial bound"
        };
        svg.push_str(&format!("<rect class=\"mark {}\" x=\"0\" y=\"3\" width=\"{}\" height=\"12\" rx=\"3\"><title>{proven}: {} bytes</title></rect></svg>",
            if bound.complete { "s1" } else { "s2" },
            length(bound.bytes, most),
            grouped(bound.bytes)
        ));
        table.row([
            format!(
                "{}<br><small>{}</small>",
                escape(name),
                named(&bound.root, 48)
            )
            .into(),
            svg.into(),
            format!(
                "{}{}",
                grouped(bound.bytes),
                if bound.complete { "" } else { " + ?" }
            )
            .into(),
            allocated.map_or_else(|| "—".to_owned(), grouped).into(),
            grouped(bound.maximum_frame).into(),
        ]);
    }
    out.push_str(&table.html());
    out.push_str("<div class=\"legend\"><span><i style=\"background:var(--s1)\"></i>proven bound</span><span><i style=\"background:var(--s2)\"></i>partial bound</span><span><i style=\"background:var(--track)\"></i>allocated</span></div>");
    if let Some(stack) = interrupt_stack(analyzed) {
        guards(out, &stack.guards);
        out.push_str("<div class=\"two\"><div><h3>Interrupt stack by level (bytes)</h3>");
        let mut rows = Vec::new();
        for hart in &stack.harts {
            for level in &hart.levels {
                let (bytes, partial) = depth(level.bound);
                rows.push((
                    format!("hart {} {}", hart.core, escape(&level.label)),
                    bytes,
                    format!("hart {} {}{partial}", hart.core, level.label),
                ));
            }
        }
        out.push_str(&bars(&rows, "bytes"));
        out.push_str("</div><div>");
        shares(out, analyzed);
        out.push_str("</div></div>");
    } else {
        shares(out, analyzed);
    }
    frames(out, analyzed);
    worst_chain(out, analyzed);
}

/// The largest frames of each ELF against the limit.
fn frames(out: &mut String, analyzed: &Analyzed) {
    let mut table = Table::new([
        ("ELF", Column::Text),
        ("function", Column::Name),
        ("bytes", Column::Number),
        ("limit", Column::Number),
    ]);
    let mut has_rows = false;
    for (elf, frames) in parts(analyzed, |part| match part {
        Part::Frames { elf, frames } => Some((*elf, frames)),
        _ => None,
    }) {
        for frame in &frames.listed {
            has_rows = true;
            table.row([
                elf.name().into(),
                named(&frame.function, 80).into(),
                grouped(frame.bytes).into(),
                if frame.excepted {
                    "excepted".to_owned()
                } else {
                    grouped(frames.limit)
                }
                .into(),
            ]);
        }
    }
    if has_rows {
        out.push_str(&format!(
            "<h3 id=\"frames\">Frames of {} bytes and more</h3>{}",
            grouped(crate::stack::LISTED_FRAME_BYTES),
            table.html()
        ));
    }
}

fn guards(out: &mut String, guards: &[Guard]) {
    out.push_str("<h3>Guards against the exception entry and the largest frame</h3>");
    let mut table = Table::new([
        ("hart", Column::Text),
        ("guard", Column::Number),
        ("exception entry", Column::Number),
        ("largest frame", Column::Number),
        ("its function", Column::Name),
        ("spare", Column::Number),
    ]);
    let mut short_of: Vec<(u32, u64, u64)> = Vec::new();
    for guard in guards {
        match guard {
            Guard::Measured {
                core,
                guard,
                exception,
                largest,
                ..
            } => {
                let (entry, partial) = depth(*exception);
                let (frame, function) = largest
                    .as_ref()
                    .map_or((0, ""), |(frame, function)| (*frame, function.as_str()));
                let need = entry.saturating_add(frame);
                let guard = u64::from(*guard);
                let spare = if guard >= need {
                    grouped(guard.saturating_sub(need))
                } else {
                    short_of.push((*core, guard, need));
                    format!("−{}", grouped(need.saturating_sub(guard)))
                };
                table.row([
                    core.to_string().into(),
                    grouped(guard).into(),
                    format!("{}{partial}", grouped(entry)).into(),
                    grouped(frame).into(),
                    named(function, 56).into(),
                    Cell::of(spare).state(if guard >= need { "" } else { "warn" }),
                ]);
            }
            Guard::Declined { core, loss } => {
                table.row([
                    core.to_string().into(),
                    Cell::of(format!("declined: {}", escape(loss))).over(5),
                ]);
            }
            Guard::Unknown { core, error } => {
                table.row([
                    core.to_string().into(),
                    Cell::of(format!("unknown: {}", escape(error))).over(5),
                ]);
            }
        }
    }
    out.push_str(&table.html());
    for (core, guard, need) in short_of {
        out.push_str(&format!("<div class=\"note\"><b>Guard smaller than a frame.</b> Hart {core}'s guard is {} bytes; the exception entry and the largest frame are {} bytes ({} more): one frame can step over the guard. Reported, not a gate.</div>",
            grouped(guard),
            grouped(need),
            grouped(need.saturating_sub(guard)),
        ));
    }
}

/// The runtime's task stack profiles.
pub(crate) fn task_profiles(analyzed: &Analyzed) -> Vec<&RootProfile> {
    analyzed
        .parts
        .iter()
        .filter_map(|part| match part {
            Part::StackProfiles {
                stack: StackReport::Runtime,
                profiles,
            } => Some(profiles.roots.iter()),
            _ => None,
        })
        .flatten()
        .collect()
}

fn shares(out: &mut String, analyzed: &Analyzed) {
    let read: Vec<(&String, &Vec<crate::stack::ShareRecord>)> = task_profiles(analyzed)
        .into_iter()
        .filter_map(|profile| match profile {
            RootProfile::Read { label, shares, .. } => Some((label, shares)),
            RootProfile::Differs { .. } => None,
        })
        .collect();
    let Some((_, first)) = read.first() else {
        return;
    };
    out.push_str("<h3>Task stacks: how many chains are deep</h3>");
    let heads: Vec<_> = first
        .iter()
        .map(|share| format!("{} %", share.percent))
        .collect();
    let mut table = Table::new(
        std::iter::once(("root", Column::Text))
            .chain(heads.iter().map(|head| (head.as_str(), Column::Number))),
    );
    for (label, shares) in &read {
        let chains = shares.iter().map(|share| {
            Cell::of(format!(
                "{}{}",
                grouped(share.chains),
                if share.at_least { "+" } else { "" }
            ))
        });
        table.row_in("", std::iter::once(escape(label).into()).chain(chains));
    }
    out.push_str(&table.html());
    out.push_str("<div class=\"meta\">Chains that reach the share of their root's bound.</div>");
}

fn worst_chain(out: &mut String, analyzed: &Analyzed) {
    for profile in task_profiles(analyzed) {
        if let RootProfile::Read {
            label,
            bound,
            worst,
            ..
        } = profile
        {
            out.push_str(&format!(
                "<h3>{}: the deepest chain, frame by frame (bytes; bound {})</h3>",
                escape(label),
                grouped(*bound)
            ));
            let rows: Vec<(String, u64, String)> = worst
                .steps
                .iter()
                .filter(|step| step.frame > 0)
                .map(|step| {
                    (
                        named(&step.function, 70),
                        step.frame,
                        short(&step.function, 60),
                    )
                })
                .collect();
            out.push_str(&bars(&rows, "bytes"));
        }
    }
}

fn interrupts(out: &mut String, analyzed: &Analyzed) {
    out.push_str("<h2 id=\"interrupts\">Harts, levels, interrupts</h2>");
    for cores in parts(analyzed, |part| match part {
        Part::Cores { cores } => Some(cores),
        _ => None,
    }) {
        let mut table = Table::new([
            ("hart", Column::Text),
            ("task stack", Column::Text),
            ("interrupt stack", Column::Text),
        ]);
        let stack = |stack: &CoreStack| match stack {
            CoreStack::Unused => "unused".to_owned(),
            CoreStack::Used { bytes } => format!("{} bytes", grouped(*bytes)),
            CoreStack::NotLinked => "used, not linked".to_owned(),
        };
        for core in &cores.cores {
            table.row([
                core.core.to_string().into(),
                stack(&core.task).into(),
                stack(&core.interrupt).into(),
            ]);
        }
        out.push_str(&table.html());
    }
    if let Some(stack) = interrupt_stack(analyzed) {
        let mut entries: Vec<_> = stack.classes.entries.iter().collect();
        entries.sort_by(|a, b| b.level.cmp(&a.level).then(a.entry.cmp(&b.entry)));
        out.push_str("<h3>Interrupt table</h3>");
        let mut table = Table::new([
            ("handler", Column::Name),
            ("what it serves", Column::Text),
            ("hart", Column::Number),
            ("level", Column::Number),
            ("class", Column::Text),
        ]);
        for entry in entries {
            table.row([
                format!("<code>{}</code>", named(&entry.handler, 56)).into(),
                escape(&entry.entry).into(),
                entry.core.to_string().into(),
                entry.level.to_string().into(),
                escape(&entry.class).into(),
            ]);
        }
        out.push_str(&table.html());
    }
}

fn stretches(out: &mut String, analyzed: &Analyzed) {
    for stretches in parts(analyzed, |part| match part {
        Part::Stretches { stretches } => Some(stretches),
        _ => None,
    }) {
        out.push_str("<h2 id=\"stretches\">Longest stretch from entry to return</h2><div class=\"meta\">In instructions, each loop passed once; not time.</div>");
        let mut roots: Vec<_> = stretches.roots.iter().collect();
        roots.sort_by(|a, b| {
            b.stretch
                .instructions
                .cmp(&a.stretch.instructions)
                .then(a.label.cmp(&b.label))
        });
        let rows: Vec<(String, u64, String)> = roots
            .iter()
            .map(|root| {
                (
                    format!(
                        "{}<br><small>{}</small>",
                        escape(&root.label),
                        named(&root.function, 44)
                    ),
                    root.stretch.instructions,
                    format!(
                        "{}{}",
                        root.label,
                        if root.stretch.at_least {
                            " (at least)"
                        } else {
                            ""
                        }
                    ),
                )
            })
            .collect();
        out.push_str(&bars(&rows, "instructions"));
        out.push_str(&format!(
            "<div class=\"meta\">{} stretches with interrupts masked.</div>",
            stretches.masked.len()
        ));
    }
}

fn placement(out: &mut String, analyzed: &Analyzed) {
    let hot = parts(analyzed, |part| match part {
        Part::HotReach { reach } => Some(reach),
        _ => None,
    });
    let stack = interrupt_stack(analyzed);
    if hot.is_empty() && stack.is_none() {
        return;
    }
    out.push_str("<h2 id=\"placement\">Placement</h2><div class=\"tiles\">");
    for reach in &hot {
        let outside = reach
            .interrupt_code
            .iter()
            .filter(|(_, reached)| reached.place != crate::hot::Place::Sram)
            .count();
        out.push_str(&tile(
            &outside.to_string(),
            "interrupt functions outside SRAM",
            if outside == 0 { "good" } else { "bad" },
        ));
        let cached = reach
            .interrupt_data
            .functions
            .iter()
            .fold(0_usize, |sum, (_, count)| sum.saturating_add(*count));
        out.push_str(&tile(
            &grouped(u64::try_from(cached).unwrap_or(u64::MAX)),
            "cached data addresses interrupt code references",
            if cached == 0 { "good" } else { "warn" },
        ));
    }
    if let Some(data) = stack.and_then(|stack| stack.data.as_ref()) {
        out.push_str(&tile(
            &grouped(data.object_bytes),
            &format!(
                "bytes of cached objects handlers touch ({} objects)",
                data.objects
            ),
            if data.object_bytes == 0 {
                "good"
            } else {
                "warn"
            },
        ));
    }
    out.push_str("</div>");
    for reach in &hot {
        hot::table(out, reach);
    }
    if let Some(stack) = stack
        && !stack.classes.strict_data.is_empty()
    {
        out.push_str("<h3>Hardware handlers' strict code reading cached memory</h3>");
        let mut table = Table::new([
            ("level", Column::Text),
            ("references", Column::Number),
            ("writable objects", Column::Number),
            ("read-only objects", Column::Number),
        ]);
        for data in &stack.classes.strict_data {
            table.row([
                escape(&data.subject).into(),
                data.references.to_string().into(),
                data.writable.len().to_string().into(),
                data.read_only.len().to_string().into(),
            ]);
        }
        out.push_str(&table.html());
    }
}

fn copies_and_sites(out: &mut String, analyzed: &Analyzed) {
    let copies = parts(analyzed, |part| match part {
        Part::Copies { copies } => Some(copies),
        _ => None,
    });
    let sites = parts(analyzed, |part| match part {
        Part::IndirectSites {
            elf: CheckedElf::Runtime,
            sites,
        } => Some(sites),
        _ => None,
    });
    if copies.is_empty() && sites.is_empty() {
        return;
    }
    out.push_str("<h2 id=\"copies\">Copies and indirect calls</h2><div class=\"two\">");
    for copies in &copies {
        let mut by_root: std::collections::BTreeMap<&str, u64> = std::collections::BTreeMap::new();
        for site in &copies.sites {
            for root in &site.roots {
                let count = by_root.entry(root.as_str()).or_default();
                *count = count.saturating_add(1);
            }
        }
        let mut rows: Vec<(&str, u64)> = by_root.into_iter().collect();
        rows.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        let rows: Vec<(String, u64, String)> = rows
            .into_iter()
            .map(|(root, count)| (escape(root), count, root.to_owned()))
            .collect();
        out.push_str("<div><h3>Copy call sites reached, by root</h3>");
        out.push_str(&bars(&rows, "copy call sites"));
        out.push_str("</div>");
    }
    for sites in &sites {
        let rows: Vec<(String, u64, String)> = sites
            .roots
            .iter()
            .filter(|root| !root.sites.is_empty())
            .map(|root| {
                (
                    escape(&root.label),
                    u64::try_from(root.sites.len()).unwrap_or(u64::MAX),
                    format!("{} ({})", root.label, root.state),
                )
            })
            .collect();
        out.push_str("<div><h3>Indirect call sites, by root</h3>");
        out.push_str(&bars(&rows, "indirect call sites"));
        out.push_str("</div>");
    }
    out.push_str("</div>");
    for copies in &copies {
        copies::table(out, copies);
    }
}

/// The definitions with the most code in the image.
fn functions(out: &mut String, analyzed: &Analyzed) {
    for generics in parts(analyzed, |part| match part {
        Part::Generics { generics } => Some(generics),
        _ => None,
    }) {
        if generics.largest.is_empty() {
            continue;
        }
        out.push_str("<h2 id=\"functions\">Largest functions</h2><div class=\"meta\">By the code of all instances of a definition, with what was inlined in them.</div>");
        let mut table = Table::new([
            ("function", Column::Name),
            ("bytes", Column::Number),
            ("instances", Column::Number),
        ]);
        for found in &generics.largest {
            table.row([
                named(&found.name, 80).into(),
                grouped(found.code.bytes).into(),
                found.code.instances.to_string().into(),
            ]);
        }
        out.push_str(&table.html());
    }
}

/// The futures above the own limit with where each lies, marked
/// where a copy of its size lies in a poll; and the large values copied in
/// a poll, each with what it is read as.
fn futures(out: &mut String, analyzed: &Analyzed) {
    let all = parts(analyzed, |part| match part {
        Part::Futures { futures } => Some(futures),
        _ => None,
    });
    for futures in all {
        let large: Vec<_> = futures
            .futures
            .iter()
            .filter(|future| future.own() > futures.own_limit)
            .collect();
        out.push_str(&format!(
            "<h2 id=\"futures\">Futures and values by value</h2><div class=\"note\">{} futures in the image's DWARF; the {} that hold more than {} bytes of their own across a wait below. A future in its holder's state, or no holder's, is made in its place; one a copy of its size in a poll reads as carried is marked. Copies of at least {} bytes in a poll are listed with what each is read as: a copy carries no type.</div>",
            futures.futures.len(),
            large.len(),
            grouped(futures.own_limit),
            grouped(VALUE_BYTES),
        ));
        if !large.is_empty() {
            let mut table = Table::new([
                ("future", Column::Name),
                ("bytes", Column::Number),
                ("of its own", Column::Number),
                ("where it lies", Column::Name),
                ("its largest member across a wait", Column::Name),
            ]);
            for future in large {
                let carried = futures.values.iter().any(|value| {
                    matches!(&value.reading, Reading::Future { futures } if futures.contains(&future.name))
                });
                let largest = future
                    .waits
                    .iter()
                    .flat_map(|wait| wait.members.iter())
                    .max_by_key(|member| member.bytes)
                    .map_or_else(String::new, |member| {
                        format!("{} {} B", escape(&member.name), grouped(member.bytes))
                    });
                table.row_in(
                    if carried { "warn" } else { "" },
                    [
                        named(&future.name, 64).into(),
                        grouped(future.bytes).into(),
                        grouped(future.own()).into(),
                        escape(&future.place(&futures.values)).into(),
                        largest.into(),
                    ],
                );
            }
            out.push_str(&table.html());
        }
        if !futures.values.is_empty() {
            out.push_str("<h3>Values copied in a poll</h3>");
            let mut table = Table::new([
                ("bytes", Column::Number),
                ("poll of", Column::Name),
                ("read as", Column::Name),
                ("source", Column::Name),
            ]);
            for value in &futures.values {
                table.row([
                    grouped(value.bytes).into(),
                    named(&value.poll, 48).into(),
                    escape(&value.reading.text()).into(),
                    match value.source.as_slice() {
                        [] => String::new(),
                        source => format!("<code>{}</code>", escape(&source.join(" <- "))),
                    }
                    .into(),
                ]);
            }
            out.push_str(&table.html());
        }
    }
}

fn warnings(out: &mut String, analyzed: &Analyzed) {
    if analyzed.warnings.is_empty() {
        return;
    }
    out.push_str("<h2 id=\"warnings\">Warnings</h2><ul>");
    for warning in &analyzed.warnings {
        out.push_str(&format!("<li>{}</li>", escape(warning)));
    }
    out.push_str("</ul>");
}

fn steps(out: &mut String, report: &Report) {
    if report.steps.is_empty() {
        return;
    }
    let total = report.steps.iter().fold(0_u64, |sum, step| {
        sum.saturating_add(u64::try_from(step.took.as_millis()).unwrap_or(u64::MAX))
    });
    out.push_str(&format!("<h2 id=\"steps\">The build's steps</h2><div class=\"meta\">Milliseconds a step, in the order they ended; {} ms in all. Steps that ran in threads overlap.</div>",
        grouped(total)
    ));
    let rows: Vec<(String, u64, String)> = report
        .steps
        .iter()
        .map(|step| {
            (
                escape(&step.name),
                u64::try_from(step.took.as_millis()).unwrap_or(u64::MAX),
                step.name.clone(),
            )
        })
        .collect();
    out.push_str(&bars(&rows, "ms"));
}

#[cfg(test)]
mod tests;
