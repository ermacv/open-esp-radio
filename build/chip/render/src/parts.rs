//! An image's two parts of the runtime's link, which the runtime's entry
//! script includes: `image.x`, what the image takes (its hot levels), the
//! same in every link of it; and `link.x`, the link's data (each hart's
//! stack sizes and guards, the sections the first link's analysis found
//! strict), which the image linker writes before each link.
//!
//! The sections both parts add are the family's `[[link.inserts]]` rows:
//! each lies after its anchor, in its anchor's region and range, for its
//! anchor's consumer. The linker matches input sections against the rules
//! in the order it reads them, and `INSERT` moves an output section, not
//! its rules: the entry includes both parts before its own sections, so a
//! part's selection is taken before the entry's wider patterns (`.text.*`)
//! could take the same input. The engine checks them against the runtime's entry
//! script ([`crate::script::scripts`] does so with the parts of an image
//! that takes everything).

use alloc::{boxed::Box, collections::BTreeSet, format, string::String, vec, vec::Vec};

use oer_build_chip_facts::Result;
use oer_build_chip_facts::sections::{
    AtBoot, Carries, Insert as Row, LEVEL, Layout, Output as Anchor, SectionImage,
};
use oer_build_chip_facts::stacks::{
    ANALYSIS_LINK, Stack, Symbol as StackSymbol, size_variable, symbol,
};
use oer_build_link_script::{
    Contents, Entry, Expr, Insert, Item, Kind, Output, Place, Range, Script, Sections, Statement,
    Symbol, render,
};

pub use oer_build_link_script::Source;

use crate::script::{link_row, refused, region_name, requirement};

/// The image's part, which the runtime's entry includes by this name.
pub const IMAGE: &str = "image.x";

/// The link's part, which the runtime's entry includes by this name.
pub const LINK: &str = "link.x";

/// A number the link takes, with what gives it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Datum {
    pub value: u32,
    pub source: Source,
}

/// One hart's stacks as a link takes them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HartStacks {
    pub hart: u32,
    pub task: Datum,
    pub interrupt: Datum,
    pub task_guard: Datum,
    pub interrupt_guard: Datum,
    /// Whether the interrupt stack is sized from its proven bound: known
    /// after the first link's analysis alone.
    pub interrupt_from_bound: Option<Datum>,
}

/// An input section of one file, as the linker selects it.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Selected {
    pub file: String,
    pub section: String,
}

/// The input sections the first link's analysis found strict, each kind
/// in its own section; none before it.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Strict {
    pub code: BTreeSet<Selected>,
    pub constants: BTreeSet<Selected>,
    pub data: BTreeSet<Selected>,
    pub zeroed: BTreeSet<Selected>,
}

/// What a runtime's link is for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Purpose {
    /// The analysis of the stacks and the strict code, which the next link's data come from.
    Analysis,
    /// The image that a chip runs.
    Image,
}

/// What a link of an image takes beside its objects.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LinkData {
    pub purpose: Purpose,
    pub stacks: Vec<HartStacks>,
    pub strict: Strict,
}

/// The anchor of `row` among the runtime's output rows, and its range.
fn anchor<'a>(rows: &'a Layout, row: &Row) -> Result<(&'a Anchor, Range)> {
    let anchor = rows
        .link
        .outputs_of(SectionImage::Runtime)
        .find(|output| output.name == row.after)
        .ok_or_else(|| format!("insert `{}`: no runtime section `{}`", row.name, row.after))?;
    let span = anchor
        .span
        .as_ref()
        .and_then(|id| {
            rows.sections
                .iter()
                .find(|span| span.image == SectionImage::Runtime && span.id == *id)
        })
        .ok_or_else(|| format!("insert `{}`: `{}` lies in no span", row.name, row.after))?;
    let range = match span.at_boot {
        AtBoot::Copied => Range::Copied,
        AtBoot::Zeroed => Range::Zeroed,
        AtBoot::Refused | AtBoot::Kept | AtBoot::AsPlaced => {
            return Err(format!(
                "insert `{}`: `{}` is neither copied nor zeroed",
                row.name, span.id
            )
            .into());
        }
    };
    Ok((anchor, range))
}

/// The block of `row`'s sections, each named and filled by `sections`.
fn block(rows: &Layout, row: &Row, sections: Vec<(String, Vec<Statement>)>) -> Result<Item> {
    let (anchor, range) = anchor(rows, row)?;
    let region = region_name(rows, SectionImage::Runtime, anchor.region)?;
    let requirement = requirement(rows, anchor)?;
    let source = link_row(format!(
        "[[link.inserts]] `{}` after `{}`",
        row.name, row.after
    ));
    Ok(Item::Sections(Sections {
        entries: sections
            .into_iter()
            .map(|(name, body)| {
                Entry::Output(Box::new(Output {
                    name,
                    region: region.into(),
                    place: Place::Follows,
                    contents: Contents::Continues(range),
                    align: Vec::new(),
                    body,
                    requirement: requirement.clone(),
                    source: source.clone(),
                }))
            })
            .collect(),
        insert: Some(Insert::After(row.after.clone())),
    }))
}

/// The rows that carry what `wanted` names, in the family's order.
fn rows_carrying(rows: &Layout, wanted: impl Fn(Carries) -> bool) -> impl Iterator<Item = &Row> {
    rows.link
        .inserts
        .iter()
        .filter(move |row| wanted(row.carries))
}

/// An image's `image.x`: the hot levels from 1 to `hot`, each its own
/// section after its row's anchor; an image that takes none adds none.
pub fn image(rows: &Layout, hot: u8) -> Result<String> {
    render(&image_script(rows, hot)?).map_err(refused)
}

pub(crate) fn image_script(rows: &Layout, hot: u8) -> Result<Script> {
    let mut items = Vec::new();
    for row in rows_carrying(rows, |carries| carries == Carries::HotLevels) {
        let levels = (1..=hot)
            .map(|level| {
                let name = row.name.replace(LEVEL, &format!("{level}"));
                (
                    name.clone(),
                    vec![Statement::Inputs(vec![format!("{name}.*")])],
                )
            })
            .collect::<Vec<_>>();
        if !levels.is_empty() {
            items.push(block(rows, row, levels)?);
        }
    }
    Ok(Script {
        header: "@generated by the image linker from the image's `hot` level and the\n\
                 family's link rows; do not edit.\n\
                 The image's part of the runtime's link."
            .into(),
        kind: Kind::Part,
        items,
    })
}

/// A link's `link.x`: each hart's stack sizes and guards, and the strict
/// sections, each kind in its row's section.
pub fn link(rows: &Layout, data: &LinkData) -> Result<String> {
    render(&link_script(rows, data)?).map_err(refused)
}

pub(crate) fn link_script(rows: &Layout, data: &LinkData) -> Result<Script> {
    let mut items = Vec::new();
    if data.purpose == Purpose::Analysis {
        items.push(Item::Symbol(Symbol {
            name: ANALYSIS_LINK.into(),
            value: Expr::Number(1),
            source: Source::new("the first link, which no chip runs", "the image linker"),
        }));
    }
    for hart in &data.stacks {
        let mut symbol_of = |name: String, datum: &Datum| {
            items.push(Item::Symbol(Symbol {
                name,
                value: Expr::Number(u64::from(datum.value)),
                source: datum.source.clone(),
            }));
        };
        symbol_of(size_variable(hart.hart, Stack::Main), &hart.task);
        symbol_of(size_variable(hart.hart, Stack::Isr), &hart.interrupt);
        symbol_of(
            symbol(hart.hart, StackSymbol::GuardBytes(Stack::Main)),
            &hart.task_guard,
        );
        symbol_of(
            symbol(hart.hart, StackSymbol::GuardBytes(Stack::Isr)),
            &hart.interrupt_guard,
        );
        if let Some(datum) = &hart.interrupt_from_bound {
            symbol_of(symbol(hart.hart, StackSymbol::IsrSizedFromBound), datum);
        }
    }
    for row in rows_carrying(rows, |carries| carries != Carries::HotLevels) {
        let selected = match row.carries {
            Carries::StrictCode => &data.strict.code,
            Carries::StrictConstants => &data.strict.constants,
            Carries::StrictData => &data.strict.data,
            Carries::StrictZeroed => &data.strict.zeroed,
            Carries::HotLevels => continue,
        };
        if selected.is_empty() {
            continue;
        }
        let body = selected
            .iter()
            .map(|selected| Statement::Selected {
                file: selected.file.clone(),
                section: selected.section.clone(),
            })
            .collect();
        items.push(block(rows, row, vec![(row.name.clone(), body)])?);
    }
    Ok(Script {
        header: "@generated by the image linker from the image's stacks and the first\n\
                 link's analysis; do not edit.\n\
                 The link's data."
            .into(),
        kind: Kind::Part,
        items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs() -> Layout {
        oer_build_chip_facts::sections::family().unwrap()
    }

    fn datum(value: u32) -> Datum {
        Datum {
            value,
            source: Source::new("a test's allocation", "parts.rs"),
        }
    }

    fn hart(hart: u32, from_bound: Option<u32>) -> HartStacks {
        HartStacks {
            hart,
            task: datum(0x4000),
            interrupt: datum(0x1000),
            task_guard: datum(0x100),
            interrupt_guard: datum(0),
            interrupt_from_bound: from_bound.map(datum),
        }
    }

    fn selected(file: &str, section: &str) -> Selected {
        Selected {
            file: file.into(),
            section: section.into(),
        }
    }

    #[test]
    fn an_image_takes_every_hot_level_up_to_its_own_after_the_hot_text() {
        let rows = inputs();
        let text = image(&rows, 2).unwrap();
        assert!(text.contains("  .hot.1.text :"), "{text}");
        assert!(text.contains("    *(.hot.2.text.*);\n"), "{text}");
        assert!(text.contains("} INSERT AFTER .hot.text;\n"), "{text}");
        assert!(!text.contains(".hot.3."), "{text}");
        // The level's section adds no alignment of its own.
        assert!(!text.contains("ALIGN(4)"), "{text}");
        assert!(!image(&rows, 0).unwrap().contains(".hot."));
    }

    #[test]
    fn a_link_names_each_hart_s_stacks_and_places_each_strict_kind_after_its_anchor() {
        let rows = inputs();
        let mut strict = Strict::default();
        strict.code.insert(selected("a.o", ".text.handler"));
        strict.zeroed.insert(selected("b.o", ".bss.state"));
        let text = link(
            &rows,
            &LinkData {
                purpose: Purpose::Image,
                stacks: vec![hart(0, Some(1)), hart(1, None)],
                strict,
            },
        )
        .unwrap();
        for line in [
            "STACK_HART0_BYTES = 0x4000;",
            "ISR_STACK_HART1_BYTES = 0x1000;",
            "__runtime_stack_hart0_guard_bytes = 0x100;",
            "__runtime_isr_stack_hart1_guard_bytes = 0;",
            "__runtime_isr_stack_hart0_sized_from_bound = 1;",
            "    \"a.o\"(\".text.handler\");",
            "    \"b.o\"(\".bss.state\");",
            "} INSERT AFTER .isr.text;",
            "} INSERT AFTER .critical.bss;",
        ] {
            assert!(text.lines().any(|known| known == line), "{line}\n{text}");
        }
        // Known after the analysis alone; a kind without sections adds none.
        assert!(!text.contains("hart1_sized_from_bound"), "{text}");
        assert!(!text.contains(".strict.rodata"), "{text}");
        assert!(!text.contains(".strict.data"), "{text}");
    }

    #[test]
    fn a_section_selected_twice_is_refused() {
        let rows = inputs();
        let mut strict = Strict::default();
        strict.code.insert(selected("a.o", ".text.handler"));
        strict.constants.insert(selected("a.o", ".text.handler"));
        let both = link_script(
            &rows,
            &LinkData {
                purpose: Purpose::Image,
                stacks: Vec::new(),
                strict,
            },
        )
        .unwrap();
        assert!(oer_build_link_script::check(&[&both]).is_err());
    }
}
