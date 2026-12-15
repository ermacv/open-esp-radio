//! What the layout's sections ([`crate::sections`]) give the sources: the
//! runtime's declarations of their bounds, the runtime's and the
//! bootstrap's entries that copy and clear them, and the layout crate's
//! table of the zeroed ones.

use super::{String, format};
use crate::sections::{AtBoot, Section, SectionImage};

fn of(sections: &[Section], image: SectionImage) -> impl Iterator<Item = &Section> {
    sections
        .iter()
        .filter(move |section| section.image == image)
}

/// The runtime's declarations of its spans' bounds and load bounds, inside
/// its existing extern block (`section_markers!()`), and `spans()`: every
/// bounded span's address range by its id, and a copied span's load image's
/// start (`<id>_load_start`), which the runtime's `layout.rs` reads.
pub fn runtime_symbols(sections: &[Section]) -> String {
    let mut text = String::from(
        "// Generated from the family's `[[sections]]`; edit those, not this.\nmacro_rules! section_markers { () => {\n",
    );
    for section in of(sections, SectionImage::Runtime) {
        for symbol in section.bounds.iter().chain(&section.load).flatten() {
            add_line!(text, "safe static {symbol}: [u8; 0];");
        }
    }
    text.push_str(
        "}; }\n/// The linked image's spans (the family's `[[sections]]`), as address\n/// ranges.\n#[derive(Clone, Debug, Eq, PartialEq)]\npub struct Spans {\n",
    );
    for section in of(sections, SectionImage::Runtime) {
        if section.bounds.is_some() {
            add_line!(
                text,
                "    /// `{}`.\n    pub {}: Range<usize>,",
                section.outputs.join("`, `"),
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
    for section in of(sections, SectionImage::Runtime) {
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
        "    la a0, {load}\n    la a1, {start}\n    la a2, {end}\n{label}:\n    beq a1, a2, {done}f\n    lw a3, 0(a0)\n    sw a3, 0(a1)\n    addi a0, a0, 4\n    addi a1, a1, 4\n    j {label}b\n{done}:"
    );
}

/// A word loop that zeroes `[start, end)`, at local labels `label` and
/// `label + 1`.
fn zero(text: &mut String, [start, end]: &[String; 2], label: u32) {
    let done = label.saturating_add(1);
    add_line!(
        text,
        "    la a0, {start}\n    la a1, {end}\n{label}:\n    beq a0, a1, {done}f\n    sw zero, 0(a0)\n    addi a0, a0, 4\n    j {label}b\n{done}:"
    );
}

/// The loops of `image`'s entry: each copied span copied and each zeroed
/// span zeroed, in the table's order, at local labels from 1. It uses
/// `a0`-`a3` and nothing else.
fn entry_loops(sections: &[Section], image: SectionImage) -> String {
    let mut text =
        String::from("    // Generated from the family's `[[sections]]`; edit those, not this.\n");
    let mut label = 1;
    for section in of(sections, image) {
        match (&section.at_boot, &section.bounds, &section.load) {
            (AtBoot::Copied, Some(bounds), Some(load)) => copy(&mut text, load, bounds, label),
            (AtBoot::Zeroed(_), Some(bounds), _) => zero(&mut text, bounds, label),
            _ => continue,
        }
        label = label.saturating_add(2);
    }
    text
}

/// The runtime entry's copies and clears (`entry.rs`, after it has left
/// the bootstrap's stack).
pub fn runtime_entry(sections: &[Section]) -> String {
    entry_loops(sections, SectionImage::Runtime)
}

/// The bootstrap's: `BOOTSTRAP_STACK_TOP reg` loads the top of its `stack`
/// span, and the clear of its zeroed spans follows.
pub fn bootstrap_entry(sections: &[Section]) -> crate::Result<String> {
    let [_, top] = of(sections, SectionImage::Bootstrap)
        .find(|section| section.id == "stack")
        .and_then(|section| section.bounds.as_ref())
        .ok_or("the bootstrap names no bounded `stack` span")?;
    Ok(format!(
        "    .macro BOOTSTRAP_STACK_TOP reg\n    la \\reg, {top}\n    .endm\n    .macro BOOTSTRAP_CLEAR\n{}    .endm\n",
        entry_loops(sections, SectionImage::Bootstrap)
    ))
}

/// The layout crate's `RUNTIME_ZEROED_REGIONS`: the runtime's zeroed and
/// refused spans, in the table's order.
pub fn zeroed_regions(sections: &[Section]) -> String {
    let mut text = String::from(
        "// Generated from the family's `[[sections]]`; edit those, not this.\n/// The runtime's zeroed regions.\npub const RUNTIME_ZEROED_REGIONS: &[ZeroedRegion] = &[\n",
    );
    for section in of(sections, SectionImage::Runtime) {
        let (zeroed_by, inputs) = match &section.at_boot {
            AtBoot::Zeroed(inputs) => ("the runtime entry (`entry.rs`)", inputs),
            AtBoot::Refused(inputs) => ("unsupported: the linker requires an empty region", inputs),
            AtBoot::Copied | AtBoot::Kept => continue,
        };
        let (Some(output), Some([start, end])) = (section.outputs.first(), &section.bounds) else {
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
