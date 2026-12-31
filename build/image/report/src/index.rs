//! The page to begin with (`index.html`): every image that was built, at each level of the
//! optimiser, with its sizes and its gates, each a link to its page; and the page of the passes.
//!
//! It is made of the records beside the images, of which it reads what it shows and no more, so a
//! record of another revision has its row as long as these lie where they do.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::memory::{Memory, Totals};
use crate::page::{document, escape, kib, short};
use crate::{Gate, Verdict};

/// The page's file name, above the images' directories.
pub const FILE: &str = "index.html";

/// The file name of the page of the passes (`cargo passes`), beside it.
pub const PASSES: &str = "passes.html";

/// What the page shows of an image's record.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct Summary {
    provenance: Origin,
    memory: Sizes,
    analysis: Checked,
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
    serde_json::from_slice(bytes).map_err(|error| error.to_string())
}

/// The gates that passed, of all, and those that did not by their names.
fn gates(gates: &[Gate]) -> String {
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
        (false, _) => format!("<td class=\"bad\">refused: {refused}</td>"),
        (true, false) => format!("<td class=\"warn\">reports: {told}</td>"),
        (true, true) => format!("<td class=\"good\">all {} passed</td>", gates.len()),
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

fn row(out: &mut String, built: &Built) {
    let link = format!(
        "<a href=\"{}/{}\">{}</a>",
        escape(&built.directory),
        crate::page::FILE,
        escape(&built.image)
    );
    match &built.record {
        Err(error) => out.push_str(&format!(
            "<tr><td>{link}</td><td class=\"warn\" colspan=\"5\">its record does not read: {}</td></tr>",
            escape(&short(error, 160))
        )),
        Ok(summary) => {
            let origin = &summary.provenance;
            out.push_str(&format!(
                "<tr><td>{link}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td>{}<td><code>{}</code>{}</td></tr>",
                summary
                    .memory
                    .image_files
                    .get("runtime.bin")
                    .map_or_else(String::new, |bytes| kib(*bytes)),
                used(summary, Memory::Sram),
                used(summary, Memory::Psram),
                gates(&summary.analysis.gates),
                escape(origin.commit.get(..9).unwrap_or(&origin.commit)),
                if origin.dirty { " (dirty)" } else { "" },
            ));
        }
    }
}

/// The page of `levels`, with a link to the page of the passes where there is one.
pub fn render(levels: &[Level], has_passes: bool) -> String {
    let mut out = String::new();
    if has_passes {
        out.push_str(&format!(
            "<p><a href=\"{PASSES}\">What a pass of the data engine and a turn of the network cost</a>, in instructions a frame</p>"
        ));
    }
    for level in levels.iter().filter(|level| !level.images.is_empty()) {
        out.push_str(&format!("<h2>Built for {}</h2><table><thead><tr><th>image</th><th class=\"n\">runtime.bin</th><th class=\"n\">SRAM</th><th class=\"n\">PSRAM</th><th>gates</th><th>commit</th></tr></thead><tbody>",
            escape(&level.name)
        ));
        for built in &level.images {
            row(&mut out, built);
        }
        out.push_str("</tbody></table>");
    }
    document(
        "Images",
        "Images",
        "Each image as its last build left it. The memory is the program's, code and data together, the stacks in it.",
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
            false,
        );
        for part in [
            "<a href=\"speed/station/report.html\">station</a></td><td class=\"n\">609.4 KB</td>",
            "<td class=\"good\">all 1 passed</td>",
            "<td class=\"bad\">refused: copies</td>",
            "<td class=\"warn\">reports: copies</td>",
            "its record does not read: missing field `gates`",
            "&lt;b&gt;",
            "<h2>Built for speed</h2>",
        ] {
            assert!(page.contains(part), "{part}\n{page}");
        }
        assert!(!page.contains("Built for size"));
        assert!(!page.contains(PASSES));
        assert!(!page.contains("<script"));
        assert!(render(&[], true).contains("<a href=\"passes.html\">"));
    }

    #[test]
    fn a_record_without_what_is_shown_is_refused() {
        assert!(summary(b"{}").is_err());
    }
}
