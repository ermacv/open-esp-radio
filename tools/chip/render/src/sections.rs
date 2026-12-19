//! What the layout's sections ([`oer_tools_chip_facts::sections`]) give the sources: the
//! runtime's declarations of their bounds, the runtime's and the
//! bootstrap's entries that copy and clear them, and the layout crate's
//! table of the zeroed ones and its `section!`, the names the code writes.

use alloc::{collections::BTreeMap, format, string::String, vec::Vec};

use oer_tools_chip_facts::{
    Widths,
    sections::{AtBoot, Layout, Section, SectionImage},
};

/// The step of the entries' loops: the ISA's word, which `lw` and `sw` move.
const STEP: u32 = Widths::WORD_BYTES;

fn of(layout: &Layout, image: SectionImage) -> impl Iterator<Item = &Section> {
    layout
        .sections
        .iter()
        .filter(move |section| section.image == image)
}

/// The runtime's declarations of its spans' bounds and load bounds, inside
/// its existing extern block (`section_markers!()`), and `spans()`: every
/// bounded span's address range by its id, and a copied span's load image's
/// start (`<id>_load_start`), which the runtime's `layout.rs` reads.
pub fn runtime_symbols(layout: &Layout) -> String {
    let mut text = String::from(
        "// Generated from the family's `[[sections]]`; edit those, not this.\nmacro_rules! section_markers { () => {\n",
    );
    for section in of(layout, SectionImage::Runtime) {
        for symbol in section.bounds.iter().chain(&section.load).flatten() {
            add_line!(text, "safe static {symbol}: [u8; 0];");
        }
    }
    text.push_str(
        "}; }\n/// The linked image's spans (the family's `[[sections]]`), as address\n/// ranges.\n#[derive(Clone, Debug, Eq, PartialEq)]\npub struct Spans {\n",
    );
    for section in of(layout, SectionImage::Runtime) {
        if section.bounds.is_some() {
            add_line!(
                text,
                "    /// `{}`.\n    pub {}: Range<usize>,",
                layout
                    .link
                    .outputs_in(section)
                    .map(|output| output.name.as_str())
                    .collect::<Vec<_>>()
                    .join("`, `"),
                section.id
            );
        }
        if section.load.is_some() {
            add_line!(
                text,
                "    /// Where `{}`'s load image starts.\n    pub {}_load_start: usize,",
                section.id,
                section.id
            );
        }
    }
    text.push_str("}\n\n/// The linked image's spans.\npub fn spans() -> Spans {\n    Spans {\n");
    for section in of(layout, SectionImage::Runtime) {
        if let Some([start, end]) = &section.bounds {
            add_line!(
                text,
                "        {}: range(addr_of!({start}), addr_of!({end})),",
                section.id
            );
        }
        if let Some([load, _]) = &section.load {
            add_line!(
                text,
                "        {}_load_start: addr_of!({load}) as usize,",
                section.id
            );
        }
    }
    text.push_str("    }\n}\n");
    text
}

/// A word loop that copies `[load, load + (end - start))` to
/// `[start, end)`, at local labels `label` and `label + 1`.
fn copy(text: &mut String, [load, _]: &[String; 2], [start, end]: &[String; 2], label: u32) {
    let done = label.saturating_add(1);
    add_line!(
        text,
        "    la a0, {load}\n    la a1, {start}\n    la a2, {end}\n{label}:\n    beq a1, a2, {done}f\n    lw a3, 0(a0)\n    sw a3, 0(a1)\n    addi a0, a0, {STEP}\n    addi a1, a1, {STEP}\n    j {label}b\n{done}:"
    );
}

/// A word loop that zeroes `[start, end)`, at local labels `label` and
/// `label + 1`.
fn zero(text: &mut String, [start, end]: &[String; 2], label: u32) {
    let done = label.saturating_add(1);
    add_line!(
        text,
        "    la a0, {start}\n    la a1, {end}\n{label}:\n    beq a0, a1, {done}f\n    sw zero, 0(a0)\n    addi a0, a0, {STEP}\n    j {label}b\n{done}:"
    );
}

/// The loops of `image`'s entry: each copied span copied and each zeroed
/// span zeroed, in the table's order, at local labels from 1. It uses
/// `a0`-`a3` and nothing else.
fn entry_loops(layout: &Layout, image: SectionImage) -> String {
    let mut text =
        String::from("    // Generated from the family's `[[sections]]`; edit those, not this.\n");
    let mut label = 1;
    for section in of(layout, image) {
        match (&section.at_boot, &section.bounds, &section.load) {
            (AtBoot::Copied, Some(bounds), Some(load)) => copy(&mut text, load, bounds, label),
            (AtBoot::Zeroed, Some(bounds), _) => zero(&mut text, bounds, label),
            _ => continue,
        }
        label = label.saturating_add(2);
    }
    text
}

/// The runtime entry's copies and clears (`entry.rs`, after it has left
/// the bootstrap's stack).
pub fn runtime_entry(layout: &Layout) -> String {
    entry_loops(layout, SectionImage::Runtime)
}

/// The first line of a generated file that lies in the tree: the door that
/// writes it and its source.
const COMMITTED: &str = "// @generated by `cargo registers generate` from the `[[sections]]` of\n\
     // chips/family/facts/layers/family.toml; do not edit.\n";

/// The bootstrap's (`chips/family/platform/bootstrap/src/generated/entry.s`):
/// `BOOTSTRAP_STACK_TOP reg` loads the top of its `stack` span, and the
/// clear of its zeroed spans follows.
pub fn bootstrap_entry(layout: &Layout) -> oer_tools_chip_facts::Result<String> {
    let [_, top] = of(layout, SectionImage::Bootstrap)
        .find(|section| section.id == "stack")
        .and_then(|section| section.bounds.as_ref())
        .ok_or("the bootstrap names no bounded `stack` span")?;
    Ok(format!(
        "{COMMITTED}    .macro BOOTSTRAP_STACK_TOP reg\n    la \\reg, {top}\n    .endm\n    .macro BOOTSTRAP_CLEAR\n{}    .endm\n",
        entry_loops(layout, SectionImage::Bootstrap)
    ))
}

/// The layout crate's `RUNTIME_ZEROED_REGIONS`
/// (`chips/family/platform/layout/src/generated/zeroed-regions.rs`): the
/// runtime's zeroed and refused spans, in the table's order.
pub fn zeroed_regions(layout: &Layout) -> String {
    let mut text = String::from(COMMITTED);
    text.push_str(
        "/// The runtime's zeroed regions.\npub const RUNTIME_ZEROED_REGIONS: &[ZeroedRegion] = &[\n",
    );
    for section in of(layout, SectionImage::Runtime) {
        let zeroed_by = match section.at_boot {
            AtBoot::Zeroed => "the runtime entry (`entry.rs`)",
            AtBoot::Refused => "unsupported: the linker requires an empty region",
            AtBoot::Copied | AtBoot::Kept => continue,
        };
        let inputs = layout.inputs(section);
        let (Some(output), Some([start, end])) = (
            layout
                .link
                .outputs_in(section)
                .next()
                .map(|output| &output.name),
            &section.bounds,
        ) else {
            continue;
        };
        add!(
            text,
            "    ZeroedRegion {{\n        output: {output:?},\n        start: {start:?},\n        end: {end:?},\n        zeroed_by: {zeroed_by:?},\n        inputs: &["
        );
        for input in inputs {
            add!(text, "{input:?}, ");
        }
        text.push_str("],\n    },\n");
    }
    text.push_str("];\n");
    text
}

/// The requirement of an output that places nothing: the code names none
/// of its inputs.
const REFUSED: &str = "refused";

/// How the code may write an input section's name: exactly, or with a
/// dotted tail of its own.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Forms {
    exact: bool,
    tail: bool,
}

/// The layout crate's `section!`
/// (`chips/family/platform/layout/src/generated/sections.rs`): an arm for
/// each input section name an output of either image places, matched by
/// its own literal, so that a name no row places fails to compile.
/// `section!(".isr.rodata")` gives the name; `section!(".critical.data",
/// "executor")` gives `.critical.data.executor`, where the row takes
/// `.critical.data.*`. A pattern with another wildcard, `COMMON`, and the
/// inputs of an output that places nothing (`requires = "refused"`) have no
/// arm.
pub fn section_names(layout: &Layout) -> String {
    let mut names: BTreeMap<&str, (Forms, Vec<String>)> = BTreeMap::new();
    for output in layout
        .link
        .outputs
        .iter()
        .filter(|output| output.requires != REFUSED)
    {
        let at = format!("{:?} `{}`", output.image, output.name).to_lowercase();
        for pattern in output.patterns() {
            let (name, tail) = match pattern.strip_suffix(".*") {
                Some(prefix) => (prefix, true),
                None => (pattern.as_str(), false),
            };
            if name.contains('*') || !name.starts_with('.') {
                continue;
            }
            let (forms, outputs) = names.entry(name).or_default();
            if tail {
                forms.tail = true;
            } else {
                forms.exact = true;
            }
            if !outputs.contains(&at) {
                outputs.push(at.clone());
            }
        }
    }
    let mut text = String::from(
        "// @generated by `cargo registers generate` from the `[link]` rows of\n\
         // chips/family/facts/layers/family.toml; do not edit.\n\
         /// An input section's name as the links place it: `section!(\".name\")`,\n\
         /// or `section!(\".name\", \"tail\")` for `.name.tail` where a row takes\n\
         /// `.name.*`. A name no row places has no arm and fails to compile.\n\
         #[macro_export]\n\
         macro_rules! section {\n",
    );
    for (name, (forms, outputs)) in &names {
        add_line!(text, "    // {}.", outputs.join(", "));
        if forms.exact {
            add_line!(text, "    ({name:?}) => {{ {name:?} }};");
        }
        if forms.tail {
            add_line!(
                text,
                "    ({name:?}, $tail:expr) => {{ concat!({:?}, $tail) }};",
                format!("{name}.")
            );
        }
    }
    text.push_str("}\n");
    text
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::vec::Vec;

    use oer_tools_chip_facts::sections::family;

    use super::*;

    #[test]
    fn the_entries_copy_and_clear_the_spans_in_the_table_s_order() {
        let layout = family().unwrap();
        let runtime = runtime_entry(&layout);
        let order: Vec<&str> = runtime
            .lines()
            .filter_map(|line| line.trim().strip_prefix("la a1, "))
            .collect();
        assert_eq!(
            order,
            [
                "__runtime_data_start",
                "__runtime_bss_end",
                "__runtime_isr_text_start",
                "__runtime_critical_data_start",
                "__runtime_critical_bss_end",
                "__runtime_dma_data_start",
                "__runtime_dma_bss_end",
                "__runtime_hot_text_start",
            ]
        );
        let bootstrap = bootstrap_entry(&layout).unwrap();
        assert!(bootstrap.contains("la \\reg, __bootstrap_stack_top"));
        assert!(bootstrap.contains("la a0, __bootstrap_bss_start\n    la a1, __bootstrap_bss_end"));
        // Every loop has labels of its own.
        let labels: Vec<&str> = runtime.lines().filter(|line| line.ends_with(':')).collect();
        let distinct: BTreeSet<&&str> = labels.iter().collect();
        assert_eq!(labels.len(), distinct.len());
    }

    #[test]
    fn the_code_names_what_a_row_places_and_nothing_it_refuses() {
        let names = section_names(&family().unwrap());
        let arms: Vec<&str> = names
            .lines()
            .filter_map(|line| line.trim().strip_prefix('('))
            .collect();
        // A row that takes `.name.*` gives the tail form; a row that takes
        // `.name` alone the exact one.
        assert!(arms.iter().any(|arm| arm.starts_with(
            "\".critical.data\", $tail:expr) => { concat!(\".critical.data.\", $tail) }"
        )));
        assert!(arms.contains(&"\".retained.boot_stage\") => { \".retained.boot_stage\" };"));
        assert!(
            !arms
                .iter()
                .any(|arm| arm.starts_with("\".retained.boot_stage\", "))
        );
        // The bootstrap's own rows have arms too.
        assert!(arms.contains(&"\".psram.runtime.payload\") => { \".psram.runtime.payload\" };"));
        // What an output refuses, `COMMON` and a pattern with an inner
        // wildcard have none.
        for absent in ["\".noinit\"", "\".rtc_fast.bss\"", "COMMON", "\".hot"] {
            assert!(
                !arms.iter().any(|arm| arm.starts_with(absent)),
                "{absent} has an arm"
            );
        }
        // Each name has one comment naming the outputs that place it.
        assert!(names.contains("    // runtime `.critical.data`, bootstrap `.data`.\n"));
    }

    #[test]
    fn the_committed_boot_chain_files_are_the_table_s() {
        const REGENERATE: &str = "run `cargo registers generate --chip esp32s31`";
        let layout = family().unwrap();
        assert!(
            include_str!(
                "../../../../chips/family/platform/layout/src/generated/zeroed-regions.rs"
            ) == zeroed_regions(&layout),
            "the layout's generated/zeroed-regions.rs is not the table's: {REGENERATE}"
        );
        assert!(
            include_str!("../../../../chips/family/platform/layout/src/generated/sections.rs")
                == section_names(&layout),
            "the layout's generated/sections.rs is not the table's: {REGENERATE}"
        );
        assert!(
            include_str!("../../../../chips/family/platform/bootstrap/src/generated/entry.s")
                == bootstrap_entry(&layout).unwrap(),
            "the bootstrap's generated/entry.s is not the table's: {REGENERATE}"
        );
    }
}
