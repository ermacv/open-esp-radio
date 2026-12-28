use std::{string::String, vec::Vec};

use super::*;

/// One span of the runtime with `id`, bounded, of kind `at_boot`.
fn span(id: &str, at_boot: AtBoot) -> Section {
    Section {
        image: SectionImage::Runtime,
        id: String::from(id),
        bounds: Some([format!("{id}_start"), format!("{id}_end")]),
        load: None,
        at_boot,
    }
}

#[test]
fn the_check_refuses_what_a_span_s_kind_cannot_be() {
    assert!(check(&[span("kept", AtBoot::Kept)]).is_ok());
    let duplicate = [span("a", AtBoot::Kept), span("a", AtBoot::Kept)];
    assert!(check(&duplicate).is_err());
    assert!(check(&[span("Not-an-id", AtBoot::Kept)]).is_err());
    // A copy needs its load image, a zeroed or refused span its bounds.
    assert!(check(&[span("copied", AtBoot::Copied)]).is_err());
    assert!(check(&[span("zeroed", AtBoot::Zeroed)]).is_ok());
    let mut unbounded = span("refused", AtBoot::Refused);
    unbounded.bounds = None;
    assert!(check(&[unbounded]).is_err());
    // The bootstrap copies nothing.
    let mut copied = span("c", AtBoot::Copied);
    copied.load = Some([String::from("l0"), String::from("l1")]);
    assert!(check(&[copied.clone()]).is_ok());
    copied.image = SectionImage::Bootstrap;
    assert!(check(&[copied]).is_err());
}

/// Whether the check refuses the family's layout with `from` replaced by
/// `to` in its text.
fn refused(from: &str, to: &str) -> bool {
    const FAMILY: &str = "soc/espressif/family/facts/layers/family.toml";
    let text = crate::tracked::text(FAMILY).unwrap();
    assert!(text.contains(from), "{from}");
    let mut table: Table = toml::from_str(&text.replacen(from, to, 1)).unwrap();
    let layout = Layout {
        sections: table.remove("sections").unwrap().try_into().unwrap(),
        link: table.remove("link").unwrap().try_into().unwrap(),
    };
    layout.check().is_err()
}

#[test]
fn the_family_s_rows_pass_their_check() {
    let layout = family().unwrap();
    assert!(layout.link.outputs_of(SectionImage::Runtime).count() > 10);
    assert_eq!(
        layout.link.entry(SectionImage::Runtime).entry,
        "_runtime_start"
    );
}

#[test]
fn an_output_row_names_a_known_requirement_and_span() {
    assert!(refused("requires = \"dma\"", "requires = \"fast\""));
    assert!(refused("span = \"dma_bss\"", "span = \"dma_heap\""));
    // A second output of one name in one image.
    assert!(refused("name = \".isr.end\"", "name = \".isr.text\""));
}

#[test]
fn a_span_needs_an_output_and_a_zeroed_one_its_inputs() {
    // The bootstrap's stack span loses its only output.
    assert!(refused("span = \"stack\"\n", ""));
    // The runtime's `.dma.bss` takes no input.
    assert!(refused(
        "requires = \"dma\"\ninputs = [[\".dma.bss\", \".dma.bss.*\"]]",
        "requires = \"dma\""
    ));
}

#[test]
fn a_symbol_is_defined_once_in_its_image() {
    assert!(refused(
        "{ mark = \"__bootstrap_trap_start\" }",
        "{ mark = \"__bootstrap_text_end\" }"
    ));
}

#[test]
fn the_zeroed_inputs_are_the_runtime_s_zeroed_and_refused_spans_in_order() {
    let inputs = family().unwrap().zeroed_inputs();
    assert_eq!(inputs.first().map(String::as_str), Some(".sbss"));
    assert!(inputs.contains(&String::from(".dram2_uninit.*")));
    assert!(inputs.contains(&String::from(".dma.bss.*")));
    // The bootstrap's zeroed inputs are not the runtime's.
    assert_eq!(inputs.iter().filter(|input| *input == ".bss").count(), 1);
    assert!(!inputs.contains(&String::from(".data")));
    assert!(!inputs.contains(&String::from(".retained.records")));
}

#[test]
fn a_placement_span_stands_for_its_first_start_and_its_last_end() {
    let mut table: Table = toml::from_str(
        "[[sections]]\nimage = 'runtime'\nid = 'a'\nbounds = ['a0', 'a1']\nat-boot = 'kept'\n\
         [[sections]]\nimage = 'runtime'\nid = 'b'\nbounds = ['b0', 'b1']\nat-boot = 'kept'\n\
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
    for (start, end) in [
        ("__runtime_data_start", "__runtime_data_end"),
        ("__runtime_bss_start", "__runtime_bss_end"),
    ] {
        assert!(ranges.contains(&[String::from(start), String::from(end)]));
    }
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
fn each_standard_section_takes_the_image_s_word_or_the_chip_s_and_no_other_section_does() {
    use crate::{RuntimeRegion, StandardSection};

    let (facts, _) = crate::tracked::facts("esp32s31").unwrap();
    let chip = facts.memory.expect("memory").sections;
    let regions = |regions: &crate::StandardSections| {
        let layout = family().unwrap().placed(regions);
        StandardSection::ALL.map(|section| {
            let name = format!(".{}", section.name());
            let row = layout
                .link
                .outputs_of(SectionImage::Runtime)
                .find(|output| output.name == name)
                .unwrap();
            row.region
        })
    };
    assert_eq!(regions(&chip), [LinkRegion::Psram; 4]);
    let image =
        chip.with(|section| (section == StandardSection::Bss).then_some(RuntimeRegion::Sram));
    assert_eq!(
        regions(&image),
        [
            LinkRegion::Psram,
            LinkRegion::Psram,
            LinkRegion::Psram,
            LinkRegion::Sram
        ]
    );
    // A section's word is of the runtime's section of that name.
    assert!(refused(
        "region = { standard = \"bss\" }",
        "region = { standard = \"data\" }"
    ));
}

#[test]
fn an_insert_lies_inside_a_span_its_boot_copies_or_zeroes() {
    // After the span's last member, outside any span, or after no section.
    assert!(refused("after = \".isr.text\"", "after = \".isr.end\""));
    assert!(refused("after = \".isr.text\"", "after = \".text\""));
    assert!(refused("after = \".isr.text\"", "after = \".missing\""));
    // The level's placeholder belongs to the hot levels alone.
    assert!(refused(
        "name = \".strict.text\"",
        "name = \".strict.{level}\""
    ));
    assert!(refused(
        "name = \".hot.{level}.text\"",
        "name = \".hot.text.levels\""
    ));
}
