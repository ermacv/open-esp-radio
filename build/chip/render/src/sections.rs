//! What the layout's sections ([`oer_build_chip_facts::sections`]) give the sources: the
//! runtime's declarations of their bounds, the runtime's and the
//! bootstrap's entries that copy and clear them, and the layout crate's
//! table of the zeroed ones and its `section!`, the names the code writes.

use alloc::{collections::BTreeMap, format, string::String, vec::Vec};

use oer_build_chip_facts::{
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

/// The spans that hold the runtime's code: its text, the strict code and the hot one. The link writes their
/// ends as a table (`body = "code-spans"`), which the runtime reads by this count.
pub(crate) const CODE: [&str; 3] = ["text", "isr", "hot_text"];

/// The runtime's declarations of its spans' bounds and load bounds and of the table of its code's spans,
/// inside its existing extern block (`section_markers!()`), and `spans()`: every
/// bounded span's address range by its id, a copied span's load image's
/// start (`<id>_load_start`), and each requirement's one span by its name, which the runtime's
/// `layout.rs` reads.
pub fn runtime_symbols(layout: &Layout) -> String {
    let mut text = String::from(
        "// Generated from the family's `[[sections]]`; edit those, not this.\nmacro_rules! section_markers { () => {\n",
    );
    for section in of(layout, SectionImage::Runtime) {
        for symbol in section.bounds.iter().chain(&section.load).flatten() {
            add_line!(text, "safe static {symbol}: [u8; 0];");
        }
    }
    add_line!(
        text,
        "safe static {}: [[u32; 2]; CODE_SPANS];",
        layout.link.symbols.code_spans
    );
    text.push_str("}; }\n");
    add!(
        text,
        "/// The spans that hold the image's code.\n#[cfg(chip_vectors)]\npub(crate) const CODE_SPANS: usize = {};\n",
        CODE.len()
    );
    text.push_str(
        "/// The linked image's spans (the family's `[[sections]]`), as address\n/// ranges.\n#[derive(Clone, Debug, Eq, PartialEq)]\npub struct Spans {\n",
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
    let whole = one_spans(layout, SectionImage::Runtime);
    for (need, _) in &whole {
        add_line!(
            text,
            "    /// Every output that `{}` places, and nothing else.\n    pub {}: Range<usize>,",
            need.name,
            need.name
        );
    }
    text.push_str("}\n\n/// The linked image's spans.\npub fn spans() -> Spans {\n    Spans {\n");
    for (need, [start, end]) in &whole {
        add_line!(
            text,
            "        {}: range(addr_of!({start}), addr_of!({end})),",
            need.name
        );
    }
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

/// The requirements of `image`'s outputs that are one span, each with the span's name and its
/// first output's start and its last one's end.
pub fn one_spans(layout: &Layout, image: SectionImage) -> Vec<(OneSpan, [String; 2])> {
    layout
        .link
        .requirements
        .iter()
        .filter_map(|need| {
            let name = need.one_span.clone()?;
            let mut bounds = layout
                .link
                .outputs
                .iter()
                .filter(|output| output.image == image && output.requires == need.name)
                .filter_map(|output| {
                    let id = output.span.as_deref()?;
                    of(layout, image)
                        .find(|section| section.id == id)?
                        .bounds
                        .clone()
                });
            let [start, end] = bounds.next()?;
            let end = bounds.next_back().map_or(end, |[_, end]| end);
            Some((
                OneSpan {
                    requirement: need.name.clone(),
                    name,
                },
                [start, end],
            ))
        })
        .collect()
}

/// A requirement whose outputs are one span, and the span's name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OneSpan {
    pub requirement: String,
    pub name: String,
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

/// The first lines of a file rendered from the table: its source.
const RENDERED: &str = "// @generated from the `[[sections]]` of\n\
     // soc/espressif/family/decisions/layers/link.toml.\n";

/// The bootstrap's `entry.s`, which its recipe renders:
/// `BOOTSTRAP_STACK_TOP reg` loads the top of its `stack` span, and the
/// clear of its zeroed spans follows.
pub fn bootstrap_entry(layout: &Layout) -> oer_build_chip_facts::Result<String> {
    let [_, top] = of(layout, SectionImage::Bootstrap)
        .find(|section| section.id == "stack")
        .and_then(|section| section.bounds.as_ref())
        .ok_or("the bootstrap names no bounded `stack` span")?;
    Ok(format!(
        "{RENDERED}    .macro BOOTSTRAP_STACK_TOP reg\n    la \\reg, {top}\n    .endm\n    .macro BOOTSTRAP_CLEAR\n{}    .endm\n",
        entry_loops(layout, SectionImage::Bootstrap)
    ))
}

/// One of the runtime's zeroed regions, as the layout crate's
/// `ZeroedRegion` states it.
struct Zeroed<'l> {
    /// The output section that opens it.
    output: &'l str,
    start: &'l str,
    end: &'l str,
    zeroed_by: &'static str,
    inputs: Vec<&'l str>,
}

/// The runtime's zeroed and refused spans, in the table's order.
fn zeroed(layout: &Layout) -> Vec<Zeroed<'_>> {
    of(layout, SectionImage::Runtime)
        .filter_map(|section| {
            let zeroed_by = match section.at_boot {
                AtBoot::Zeroed => "the runtime entry (`entry.rs`)",
                AtBoot::Refused => "unsupported: the linker requires an empty region",
                AtBoot::Copied | AtBoot::Kept | AtBoot::AsPlaced => return None,
            };
            let output = layout.link.outputs_in(section).next()?;
            let [start, end] = section.bounds.as_ref()?;
            Some(Zeroed {
                output: &output.name,
                start,
                end,
                zeroed_by,
                inputs: layout.inputs(section).map(String::as_str).collect(),
            })
        })
        .collect()
}

/// The layout crate's `RUNTIME_ZEROED_REGIONS` (`zeroed-regions.rs`,
/// which its recipe renders).
pub fn zeroed_regions(layout: &Layout) -> String {
    let mut text = String::from(RENDERED);
    text.push_str(
        "/// The runtime's zeroed regions.\npub const RUNTIME_ZEROED_REGIONS: &[ZeroedRegion] = &[\n",
    );
    for Zeroed {
        output,
        start,
        end,
        zeroed_by,
        inputs,
    } in zeroed(layout)
    {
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

/// The octets that both links keep for the bootstrap's words of a start (`start-words.rs`), which
/// `soc/espressif/family/starts` compares with the words.
pub fn start_words() -> String {
    format!(
        "/// What the links keep below the boot's stage word.\n\
         const START_WORDS_BYTES: usize = {};\n",
        oer_build_chip_boot_chain::second_stage::START_BYTES
    )
}

/// The layout crate's `section!` (`sections.rs`, which its recipe
/// renders): an arm for
/// each input section name an output of either image places, matched by
/// its own literal, so that a name no row places fails to compile.
/// `section!(".retained.boot_stage")` gives the name; `section!(".critical.data",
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
        "// @generated from the `[link]` rows of\n\
         // soc/espressif/family/decisions/layers/link.toml.\n\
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

    use oer_build_chip_facts::sections::family;

    use super::*;

    #[test]
    fn the_entries_copy_and_clear_the_spans_in_the_table_s_order() {
        // Of an image whose standard sections are all copied.
        let everywhere = oer_build_chip_facts::RuntimeRegion::Sram;
        let layout = family()
            .unwrap()
            .placed(&oer_build_chip_facts::StandardSections {
                text: everywhere,
                rodata: everywhere,
                data: everywhere,
                bss: everywhere,
            });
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
                "__runtime_dma_bss_end",
                "__runtime_hot_text_start",
                "__runtime_rodata_start",
                "__runtime_text_start",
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

    /// The DMA memory is one span: from its first output's start to its last one's end, by a name of
    /// its own.
    #[test]
    fn the_dma_memory_is_one_span_of_all_its_outputs() {
        let layout = family().unwrap();
        let spans = one_spans(&layout, SectionImage::Runtime);
        let [(span, [start, end])] = spans.as_slice() else {
            panic!("one: {spans:?}");
        };
        assert_eq!(
            (span.requirement.as_str(), span.name.as_str()),
            ("dma", "dma")
        );
        assert_eq!(
            (start.as_str(), end.as_str()),
            ("__runtime_dma_bss_start", "__runtime_dma_bss_end")
        );
        assert!(runtime_symbols(&layout).contains(
            "dma: range(addr_of!(__runtime_dma_bss_start), addr_of!(__runtime_dma_bss_end)),"
        ));
        assert_eq!(one_spans(&layout, SectionImage::Bootstrap), []);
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

    /// The output section a line opens: `.name <address> [(NOLOAD)] : …`.
    fn opens(line: &str) -> Option<&str> {
        let name = line.split_whitespace().next()?;
        (name.starts_with('.') && line.contains(" :")).then_some(name)
    }

    /// The body of output section `name` of `script` and whether it is
    /// `NOLOAD`.
    fn output_section<'s>(script: &'s str, name: &str) -> Option<(bool, &'s str)> {
        let header = script.lines().find(|line| opens(line) == Some(name))?;
        let (_, rest) = script.split_once(header)?;
        let (body, _) = rest.split_once('{')?.1.split_once('}')?;
        Some((header.contains("(NOLOAD)"), body))
    }

    /// The input patterns of a section body: every name inside `*( … )`.
    fn patterns(body: &str) -> Vec<&str> {
        body.split("*(")
            .skip(1)
            .filter_map(|rest| rest.split(')').next())
            .flat_map(str::split_whitespace)
            .collect()
    }

    /// The S31's runtime script, rendered from the rows of the regions.
    fn runtime_script() -> String {
        crate::script::tracked("esp32s31").unwrap().0.runtime
    }

    #[test]
    fn every_zeroed_region_matches_its_noload_output_section() {
        let (layout, script) = (family().unwrap(), runtime_script());
        let regions = zeroed(&layout);
        assert!(!regions.is_empty());
        for region in regions {
            let (noload, body) = output_section(&script, region.output)
                .unwrap_or_else(|| panic!("{} is not in the linker script", region.output));
            assert!(noload, "{} must be NOLOAD", region.output);
            let (mut expected, mut found) = (region.inputs.clone(), patterns(body));
            expected.sort_unstable();
            found.sort_unstable();
            assert_eq!(found, expected, "{}", region.output);
            assert!(
                body.contains(&format!("{} = ABSOLUTE(.)", region.start)),
                "{}",
                region.start
            );
            // A range that continues ends in its closing output.
            let end = format!("{} = ABSOLUTE(.)", region.end);
            let closing = output_section(&script, &format!("{}.end", region.output));
            assert!(
                body.contains(&end) || closing.is_some_and(|(_, body)| body.contains(&end)),
                "{}",
                region.end
            );
        }
    }

    #[test]
    fn every_noload_section_with_a_bss_range_is_a_zeroed_region() {
        let (layout, script) = (family().unwrap(), runtime_script());
        let regions = zeroed(&layout);
        let mut ranges = 0;
        for line in script.lines() {
            let Some(name) = opens(line).filter(|_| line.contains("(NOLOAD)")) else {
                continue;
            };
            let (_, body) = output_section(&script, name).unwrap();
            if body.contains("bss_start = ABSOLUTE(.)") {
                ranges += 1;
                assert!(
                    regions.iter().any(|region| region.output == name),
                    "{name} is a zeroed NOLOAD section the layout crate does not list"
                );
            }
        }
        assert!(ranges > 0);
    }
}
