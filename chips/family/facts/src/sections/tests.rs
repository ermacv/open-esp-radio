use std::{collections::BTreeSet, string::String, vec::Vec};

use super::*;
use crate::generate;

const RUNTIME: &[&str] = &[include_str!(
    "../../../platform/layout/linker/runtime/sections.x"
)];
const BOOTSTRAP: &[&str] = &[
    include_str!("../../../platform/layout/linker/bootstrap/sections.x"),
    include_str!("../../../platform/layout/linker/bootstrap/flash-sections.x"),
];

fn scripts(image: SectionImage) -> &'static [&'static str] {
    match image {
        SectionImage::Runtime => RUNTIME,
        SectionImage::Bootstrap => BOOTSTRAP,
    }
}

/// `text` without its `/* … */` comments.
fn uncommented(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("/*") {
        out.push_str(before);
        rest = after.split_once("*/").map_or("", |(_, after)| after);
    }
    out.push_str(rest);
    out
}

fn identifier(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$'
}

/// Every symbol a script defines: a line `name = …;` (no `PROVIDE`, not the
/// location counter).
fn defined(image: SectionImage) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for script in scripts(image) {
        for line in uncommented(script).lines() {
            let line = line.trim();
            let Some((name, value)) = line.split_once('=') else {
                continue;
            };
            let name = name.trim();
            if !value.starts_with('=')
                && !name.is_empty()
                && name.chars().all(identifier)
                && !name.starts_with(|c: char| c.is_ascii_digit())
            {
                names.insert(String::from(name));
            }
        }
    }
    names
}

/// Every output section a script places, in its order: a line that begins
/// with a section's name and holds the `:` of its description.
fn outputs(image: SectionImage) -> Vec<String> {
    let mut names = Vec::new();
    for script in scripts(image) {
        for line in uncommented(script).lines() {
            let line = line.trim();
            let Some(first) = line.split_whitespace().next() else {
                continue;
            };
            if first.len() > 1 && first.starts_with('.') && line.contains(':') {
                names.push(String::from(first));
            }
        }
    }
    names
}

/// The body of output section `name` and whether it is `NOLOAD`.
fn body(image: SectionImage, name: &str) -> Option<(bool, String)> {
    for script in scripts(image) {
        let script = uncommented(script);
        let Some(header) = script.lines().find(|line| {
            let line = line.trim_start();
            line.split_whitespace().next() == Some(name) && line.contains(':')
        }) else {
            continue;
        };
        let (before, _) = script.split_once(header)?;
        let (_, open) = script.strip_prefix(before)?.split_once('{')?;
        let (inside, _) = open.split_once('}')?;
        return Some((header.contains("(NOLOAD)"), String::from(inside)));
    }
    None
}

/// The input patterns of a section body: every name inside `*( … )`.
fn patterns(body: &str) -> BTreeSet<String> {
    let mut patterns = BTreeSet::new();
    let mut rest = body;
    while let Some((_, inner)) = rest.split_once("*(") {
        let (names, after) = inner.split_once(')').unwrap();
        patterns.extend(names.split_whitespace().map(String::from));
        rest = after;
    }
    patterns
}

#[test]
fn the_scripts_define_exactly_the_names_of_the_table() {
    let sections = family().unwrap();
    for image in [SectionImage::Runtime, SectionImage::Bootstrap] {
        let table: BTreeSet<String> = sections
            .iter()
            .filter(|section| section.image == image)
            .flat_map(Section::symbols)
            .map(String::from)
            .collect();
        assert_eq!(defined(image), table, "{image:?}");
    }
}

#[test]
fn every_span_s_outputs_lie_in_its_script_in_their_order() {
    let sections = family().unwrap();
    for section in &sections {
        let placed = outputs(section.image);
        let at: Vec<usize> = section
            .outputs
            .iter()
            .map(|output| {
                placed
                    .iter()
                    .position(|each| each == output)
                    .unwrap_or_else(|| panic!("{} is not in its script", output))
            })
            .collect();
        assert!(
            at.windows(2).all(|pair| pair[0] < pair[1]),
            "{}",
            section.id
        );
    }
}

#[test]
fn a_zeroed_or_refused_span_is_noload_and_takes_exactly_its_inputs() {
    for section in family().unwrap() {
        let (AtBoot::Zeroed(inputs) | AtBoot::Refused(inputs)) = &section.at_boot else {
            continue;
        };
        let [output] = section.outputs.as_slice() else {
            panic!("{}: one output", section.id);
        };
        let (noload, body) = body(section.image, output).unwrap();
        assert!(noload, "{output}");
        let inputs: BTreeSet<String> = inputs.iter().cloned().collect();
        assert_eq!(patterns(&body), inputs, "{output}");
    }
}

#[test]
fn the_zeroed_inputs_are_the_runtime_s_zeroed_and_refused_spans_in_order() {
    let sections = family().unwrap();
    let inputs = zeroed_inputs(&sections);
    assert_eq!(inputs.first().map(String::as_str), Some(".sbss"));
    assert!(inputs.contains(&String::from(".dram2_uninit.*")));
    // The bootstrap's zeroed inputs are not the runtime's.
    assert_eq!(inputs.iter().filter(|input| *input == ".bss").count(), 1);
    assert!(!inputs.contains(&String::from(".data")));
}

/// One span of `image` with `id`, copied, from the table's first row.
fn span(id: &str, at_boot: AtBoot) -> Section {
    Section {
        image: SectionImage::Runtime,
        id: String::from(id),
        outputs: alloc::vec![String::from(".x")],
        bounds: Some([format!("{id}_start"), format!("{id}_end")]),
        load: None,
        at_boot,
        marks: Vec::new(),
    }
}

#[test]
fn the_check_refuses_what_a_span_s_kind_cannot_be() {
    assert!(check(&[span("kept", AtBoot::Kept)]).is_ok());
    let duplicate = [span("a", AtBoot::Kept), span("a", AtBoot::Kept)];
    assert!(check(&duplicate).is_err());
    assert!(check(&[span("Not-an-id", AtBoot::Kept)]).is_err());
    // A copy needs its load image, a zeroed or refused span its inputs and
    // its bounds.
    assert!(check(&[span("copied", AtBoot::Copied)]).is_err());
    assert!(check(&[span("zeroed", AtBoot::Zeroed(Vec::new()))]).is_err());
    assert!(check(&[span("refused", AtBoot::Refused(Vec::new()))]).is_err());
    let inputs = || alloc::vec![String::from(".x")];
    assert!(check(&[span("zeroed", AtBoot::Zeroed(inputs()))]).is_ok());
    let mut unbounded = span("refused", AtBoot::Refused(inputs()));
    unbounded.bounds = None;
    assert!(check(&[unbounded]).is_err());
    // A symbol once in its image; the bootstrap copies nothing.
    let mut twice = span("b", AtBoot::Kept);
    twice.marks.push(String::from("a_start"));
    assert!(check(&[span("a", AtBoot::Kept), twice]).is_err());
    let mut copied = span("c", AtBoot::Copied);
    copied.load = Some([String::from("l0"), String::from("l1")]);
    assert!(check(&[copied.clone()]).is_ok());
    copied.image = SectionImage::Bootstrap;
    assert!(check(&[copied]).is_err());
}

#[test]
fn a_placement_span_stands_for_its_first_start_and_its_last_end() {
    let mut table: Table = toml::from_str(
        "[[sections]]\nimage = 'runtime'\nid = 'a'\noutputs = ['.a']\nbounds = ['a0', 'a1']\nat-boot = 'kept'\nmarks = []\n\
         [[sections]]\nimage = 'runtime'\nid = 'b'\noutputs = ['.b']\nbounds = ['b0', 'b1']\nat-boot = 'kept'\nmarks = []\n\
         [placement]\nimage = { span = ['a', 'b'], origin = 'x' }\nentry = { symbol = 's', span = ['b'] }\n\
         range = [{ span = ['a'], region = 'r' }]\n",
    )
    .unwrap();
    resolve_spans(&mut table).unwrap();
    let placement = &table["placement"];
    assert_eq!(placement["image"]["start"].as_str(), Some("a0"));
    assert_eq!(placement["image"]["end"].as_str(), Some("b1"));
    assert_eq!(placement["entry"]["text"][1].as_str(), Some("b1"));
    assert_eq!(placement["range"][0]["range"][0].as_str(), Some("a0"));
    assert_eq!(placement["range"][0]["range"][1].as_str(), Some("a1"));
    let mut unknown: Table =
        toml::from_str("[placement]\nrange = [{ span = ['z'], region = 'r' }]\n").unwrap();
    assert!(resolve_spans(&mut unknown).is_err());
}

#[test]
fn the_chip_s_placement_ranges_are_the_spans_bounds() {
    let placement = crate::tests::tracked("esp32s31").placement.unwrap();
    let ranges: Vec<[String; 2]> = placement
        .range
        .iter()
        .filter(|rule| rule.hart.is_none())
        .map(|rule| rule.range.clone())
        .collect();
    assert!(ranges.contains(&[
        String::from("__runtime_data_start"),
        String::from("__runtime_bss_end")
    ]));
    assert!(ranges.contains(&[
        String::from("__runtime_critical_data_start"),
        String::from("__runtime_critical_bss_end")
    ]));
    let image = placement.image.unwrap();
    assert_eq!(
        (image.start.as_str(), image.end.as_str()),
        ("__runtime_image_start", "__runtime_payload_end")
    );
}

#[test]
fn the_entries_copy_and_clear_the_spans_in_the_table_s_order() {
    let sections = family().unwrap();
    let runtime = generate::runtime_entry(&sections);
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
    let bootstrap = generate::bootstrap_entry(&sections).unwrap();
    assert!(bootstrap.contains("la \\reg, __bootstrap_stack_top"));
    assert!(bootstrap.contains("la a0, __bootstrap_bss_start\n    la a1, __bootstrap_bss_end"));
    // Every loop has labels of its own.
    let labels: Vec<&str> = runtime.lines().filter(|line| line.ends_with(':')).collect();
    let distinct: BTreeSet<&&str> = labels.iter().collect();
    assert_eq!(labels.len(), distinct.len());
}

#[test]
fn the_committed_boot_chain_files_are_the_table_s() {
    const REGENERATE: &str = "run `cargo registers generate --chip esp32s31`";
    let sections = family().unwrap();
    assert!(
        include_str!("../../../platform/layout/src/generated/zeroed-regions.rs")
            == generate::zeroed_regions(&sections),
        "the layout's generated/zeroed-regions.rs is not the table's: {REGENERATE}"
    );
    assert!(
        include_str!("../../../platform/bootstrap/src/generated/entry.s")
            == generate::bootstrap_entry(&sections).unwrap(),
        "the bootstrap's generated/entry.s is not the table's: {REGENERATE}"
    );
}

/// The region the runtime's script places output section `name` in: the
/// word after the `>` that closes its description.
fn placed_in(name: &str) -> Option<String> {
    let script = uncommented(RUNTIME[0]);
    let header = script.lines().find(|line| {
        let line = line.trim_start();
        line.split_whitespace().next() == Some(name) && line.contains(':')
    })?;
    let (before, _) = script.split_once(header)?;
    let (_, from) = script.strip_prefix(before)?.split_once('{')?;
    let (_, after) = from.split_once("} >")?;
    after.split_whitespace().next().map(String::from)
}

#[test]
fn the_runtime_places_each_standard_section_in_the_region_the_chip_names() {
    let (facts, _) = generate::tracked("esp32s31").unwrap();
    let memory = facts.memory.expect("memory");
    for (name, region) in memory.sections.each() {
        assert_eq!(
            placed_in(name).as_deref(),
            Some(region.script()),
            "{name}: the chip's `[memory] sections` and the runtime's script differ"
        );
    }
}
