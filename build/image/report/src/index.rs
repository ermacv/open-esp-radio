//! The page to begin with (`index.html`): every image that was built, at each level of the
//! optimiser, with its sizes and its gates, each a link to its page; and the page of the passes.
//!
//! It is made of the records beside the images, of which it reads what it shows and no more, so a
//! record of another revision has its row as long as these lie where they do.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::memory::{Memory, Totals};
use crate::page::{Cell, Column, Table, document, escape, kib, short};
use crate::{Gate, Report, Verdict, attention};

/// The page's file name, above the images' directories.
pub const FILE: &str = "index.html";

/// The file name of the page of the passes (`cargo passes`), beside it.
pub const PASSES: &str = "passes.html";
/// That of their history by the day (`cargo passes history`).
pub const HISTORY: &str = "passes-history.html";

/// A page beside the images' that is linked where it is there.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Beside {
    Passes,
    History,
}

impl Beside {
    pub const ALL: [Self; 2] = [Self::Passes, Self::History];

    pub const fn file(self) -> &'static str {
        match self {
            Self::Passes => PASSES,
            Self::History => HISTORY,
        }
    }

    const fn says(self) -> [&'static str; 2] {
        match self {
            Self::Passes => [
                "What the cases of the passes cost",
                "in instructions a frame",
            ],
            Self::History => ["What they cost by the day", "and which merge moved them"],
        }
    }
}

/// What the page shows of an image's record.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct Summary {
    provenance: Origin,
    memory: Sizes,
    analysis: Checked,
    /// How many rows its page has to mend, and near their limit; none for a record of another
    /// revision, which this one does not read whole.
    #[serde(skip)]
    calls: Option<[usize; 2]>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
struct Origin {
    commit: String,
    dirty: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
struct Sizes {
    elfs: BTreeMap<String, Measured>,
    image_files: BTreeMap<String, u64>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
struct Measured {
    totals: BTreeMap<Memory, Totals>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
struct Checked {
    gates: Vec<Gate>,
}

/// An image that was built: its name, the directory of its page from this one's, and what its
/// record says, or why the record says nothing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Built {
    pub image: String,
    pub directory: String,
    pub record: Result<Summary, String>,
}

/// The images of one level of the optimiser, by its name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Level {
    pub name: String,
    pub images: Vec<Built>,
}

/// What the record `bytes` says of its image.
///
/// # Errors
///
/// It is no record, or has not what the page shows.
pub fn summary(bytes: &[u8]) -> Result<Summary, String> {
    let mut summary: Summary = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
    summary.calls = Report::from_bytes(bytes).ok().map(|report| {
        let [to_mend, near_limit, _] = attention::of(&report);
        [to_mend.rows.len(), near_limit.rows.len()]
    });
    Ok(summary)
}

/// The gates that passed, of all, and those that did not by their names.
fn gates(gates: &[Gate]) -> Cell {
    let not_passed = |refused: bool| {
        let names: Vec<_> = gates
            .iter()
            .filter(|gate| match gate.verdict {
                Verdict::Passed(_) => false,
                Verdict::Refused(_) => refused,
                Verdict::ReportOnly(_) => !refused,
            })
            .map(|gate| escape(&gate.check))
            .collect();
        names.join(", ")
    };
    let (refused, told) = (not_passed(true), not_passed(false));
    match (refused.is_empty(), told.is_empty()) {
        (false, _) => Cell::of(format!("refused: {refused}")).state("bad"),
        (true, false) => Cell::of(format!("reports: {told}")).state("warn"),
        (true, true) => Cell::of(format!("all {} passed", gates.len())).state("good"),
    }
}

/// The octets of the runtime in `memory`, code and data together, for the eye.
fn used(summary: &Summary, memory: Memory) -> String {
    summary
        .memory
        .elfs
        .get("runtime")
        .and_then(|runtime| runtime.totals.get(&memory))
        .map_or_else(String::new, |totals| {
            kib([totals.code, totals.read_only, totals.ram]
                .iter()
                .fold(0_u64, |sum, bytes| sum.saturating_add(*bytes)))
        })
}

/// `count` rows of a page's first two kinds, in the colour of `state` where there is one.
fn told(count: Option<usize>, state: &'static str) -> Cell {
    match count {
        None => Cell::of("—"),
        Some(0) => Cell::of("0").state("good"),
        Some(count) => Cell::of(count.to_string()).state(state),
    }
}

fn row(table: &mut Table, built: &Built) {
    let link = format!(
        "<a href=\"{}/{}\">{}</a>",
        escape(&built.directory),
        crate::page::FILE,
        escape(&built.image)
    );
    match &built.record {
        Err(error) => {
            let why = format!("its record does not read: {}", escape(&short(error, 160)));
            table.row([link.into(), Cell::of(why).state("warn").over(7)]);
        }
        Ok(summary) => {
            let origin = &summary.provenance;
            let runtime = summary.memory.image_files.get("runtime.bin");
            table.row([
                link.into(),
                told(summary.calls.map(|[to_mend, _]| to_mend), "bad"),
                told(summary.calls.map(|[_, near_limit]| near_limit), "warn"),
                gates(&summary.analysis.gates),
                runtime.map_or_else(String::new, |bytes| kib(*bytes)).into(),
                used(summary, Memory::Sram).into(),
                used(summary, Memory::Psram).into(),
                format!(
                    "<code>{}</code>{}",
                    escape(origin.commit.get(..9).unwrap_or(&origin.commit)),
                    if origin.dirty { " (dirty)" } else { "" }
                )
                .into(),
            ]);
        }
    }
}

/// The page of `levels`, with a link to each of the pages `beside` them.
pub fn render(levels: &[Level], beside: &[Beside]) -> String {
    let mut out = String::new();
    for page in beside {
        let [name, more] = page.says();
        out.push_str(&format!(
            "<p><a href=\"{}\">{name}</a>, {more}</p>",
            page.file()
        ));
    }
    for level in levels.iter().filter(|level| !level.images.is_empty()) {
        out.push_str(&format!("<h2>Built for {}</h2>", escape(&level.name)));
        let mut table = Table::new([
            ("image", Column::Name),
            ("to mend", Column::Number),
            ("near its limit", Column::Number),
            ("gates", Column::Text),
            ("runtime.bin", Column::Number),
            ("SRAM", Column::Number),
            ("PSRAM", Column::Number),
            ("commit", Column::Text),
        ]);
        for built in &level.images {
            row(&mut table, built);
        }
        out.push_str(&table.html());
    }
    document(
        "Images",
        "Images",
        "Each image as its last build left it, with how much of it calls for attention: its page begins with that. The memory is the program's, code and data together, the stacks in it.",
        &out,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CheckedElf, Finding, Pass};

    fn built(image: &str, record: Result<Summary, String>) -> Built {
        Built {
            image: image.into(),
            directory: format!("speed/{image}"),
            record,
        }
    }

    fn record() -> Summary {
        summary(include_bytes!("page/record.json")).expect("a whole record has what is shown")
    }

    #[test]
    fn each_image_is_a_link_with_its_sizes_and_its_gates() {
        let mut passed = record();
        let gate = |verdict| Gate {
            elf: CheckedElf::Runtime,
            check: "copies".into(),
            verdict,
        };
        passed.analysis.gates = vec![gate(Verdict::Passed(Pass::Holds))];
        passed
            .memory
            .image_files
            .insert("runtime.bin".into(), 624_073);
        let mut refused = passed.clone();
        refused
            .analysis
            .gates
            .push(gate(Verdict::Refused(Finding::Failed("a".into()))));
        let mut told = passed.clone();
        told.analysis
            .gates
            .push(gate(Verdict::ReportOnly(Finding::Failed("a".into()))));
        let page = render(
            &[
                Level {
                    name: "size".into(),
                    images: Vec::new(),
                },
                Level {
                    name: "speed".into(),
                    images: vec![
                        built("station", Ok(passed)),
                        built("<b>", Ok(refused)),
                        built("log", Ok(told)),
                        built("old", Err("missing field `gates`".into())),
                    ],
                },
            ],
            &[],
        );
        for part in [
            "<a href=\"speed/station/report.html\">station</a></td><td class=\"n bad\" data-head=\"to mend\">",
            "<td class=\"n\" data-head=\"runtime.bin\">609.4 KB</td>",
            "<td class=\"good\" data-head=\"gates\">all 1 passed</td>",
            "<td class=\"bad\" data-head=\"gates\">refused: copies</td>",
            "<td class=\"warn\" data-head=\"gates\">reports: copies</td>",
            "its record does not read: missing field `gates`",
            "&lt;b&gt;",
            "<h2>Built for speed</h2>",
        ] {
            assert!(page.contains(part), "{part}\n{page}");
        }
        assert!(!page.contains("Built for size"));
        assert!(!page.contains(PASSES));
        assert!(!page.contains("<script"));
        let page = render(&[], &Beside::ALL);
        assert!(page.contains("<a href=\"passes.html\">"));
        assert!(page.contains("<a href=\"passes-history.html\">"));
    }

    #[test]
    fn a_record_without_what_is_shown_is_refused() {
        assert!(summary(b"{}").is_err());
    }

    /// A record that has more or less than this revision's still has its row, without the counts.
    #[test]
    fn a_record_of_another_revision_is_not_counted() {
        assert!(record().calls.is_some());
        let mut other: serde_json::Value =
            serde_json::from_slice(include_bytes!("page/record.json")).expect("a record");
        other["of another revision"] = 1.into();
        let read = summary(other.to_string().as_bytes()).expect("it has what is shown");
        assert_eq!(read.calls, None);
    }
}
