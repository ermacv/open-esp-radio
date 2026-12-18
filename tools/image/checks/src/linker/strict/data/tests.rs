use super::super::{InputSymbol, Placement};
use super::*;

fn section(
    file: &str,
    name: &str,
    size: u64,
    fill: Fill,
    pieces: Pieces,
    symbols: &[(&str, u64, u64)],
) -> InputSection {
    InputSection {
        file: file.into(),
        index: oer_tools_analysis_elf::SectionIndex::new(3),
        name: name.into(),
        size: Offset::of_field("fixture size", size).unwrap(),
        fill,
        pieces,
        symbols: symbols
            .iter()
            .map(|&(name, offset, size)| InputSymbol {
                name: name.into(),
                offset: Offset::of_field("fixture offset", offset).unwrap(),
                size: Offset::of_field("fixture size", size).unwrap(),
            })
            .collect(),
    }
}

fn linked(name: &str, address: u64, size: u64) -> LinkedSymbol {
    LinkedSymbol {
        name: name.into(),
        address: Address::of_field("fixture address", address).unwrap(),
        size: Offset::of_field("fixture size", size).unwrap(),
    }
}

fn reached(address: u64, function: &str) -> Reached {
    Reached {
        address: Address::of_field("fixture address", address).unwrap(),
        functions: [function.to_owned()].into(),
    }
}

#[test]
fn a_merged_block_moves_whole_by_the_member_the_code_touches() {
    let data = [section(
        "app.o",
        ".bss..L_MergedGlobals",
        24,
        Fill::Zero,
        Pieces::Whole,
        &[(".L_MergedGlobals", 0, 24), ("TAKEN", 0, 1)],
    )];
    let symbols = [
        linked(".L_MergedGlobals", 0x1000, 24),
        linked("TAKEN", 0x1000, 1),
    ];
    let selection = select(&[reached(0x1010, "handler")], &symbols, &data).unwrap();
    assert!(selection.unplaced.is_empty());
    let [object] = &selection.objects[..] else {
        panic!("one section moves: {selection:?}")
    };
    assert_eq!(object.section, ".bss..L_MergedGlobals");
    assert_eq!(object.fill, Fill::Zero);
    assert_eq!(object.section_bytes, 24);
    assert_eq!(object.reached_by, ["handler"]);
}

#[test]
fn a_whole_section_starts_at_its_symbol_less_the_symbol_s_offset() {
    let data = [section(
        "app.o",
        ".rodata.table",
        32,
        Fill::Initialized,
        Pieces::Whole,
        &[("table_tail", 16, 0)],
    )];
    let symbols = [linked("table_tail", 0x2010, 0)];
    let selection = select(
        &[reached(0x2000, "first"), reached(0x2020, "past")],
        &symbols,
        &data,
    )
    .unwrap();
    assert_eq!(selection.objects.len(), 1);
    assert_eq!(selection.objects[0].reached_by, ["first"]);
    let [unplaced] = &selection.unplaced[..] else {
        panic!("the address past the section stays: {selection:?}")
    };
    assert_eq!(unplaced.address, 0x2020);
    assert_eq!(unplaced.reached_by, ["past"]);
}

#[test]
fn a_mergeable_section_is_placed_only_by_a_symbol_s_own_extent() {
    let data = [section(
        "app.o",
        ".rodata.str1.1",
        100,
        Fill::Initialized,
        Pieces::Merged,
        &[(".L.str", 50, 4)],
    )];
    // The link moved the piece: its offset in the input says nothing of
    // where the section's other bytes are.
    let symbols = [linked(".L.str", 0x3000, 0)];
    let selection = select(
        &[reached(0x3002, "inside"), reached(0x3000 - 50, "start")],
        &symbols,
        &data,
    )
    .unwrap();
    assert_eq!(selection.objects.len(), 1);
    assert_eq!(selection.objects[0].reached_by, ["inside"]);
    assert_eq!(selection.unplaced.len(), 1);
    assert_eq!(selection.unplaced[0].reached_by, ["start"]);
}

#[test]
fn an_address_two_sections_hold_is_refused() {
    let data = [
        section(
            "a.o",
            ".data.a",
            8,
            Fill::Initialized,
            Pieces::Whole,
            &[("same", 0, 8)],
        ),
        section(
            "b.o",
            ".data.b",
            8,
            Fill::Initialized,
            Pieces::Whole,
            &[("same", 0, 8)],
        ),
    ];
    let error = select(
        &[reached(0x4004, "handler")],
        &[linked("same", 0x4000, 8)],
        &data,
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("two input sections"), "{error}");
    assert!(
        error.contains(".data.a") && error.contains(".data.b"),
        "{error}"
    );
}

#[test]
fn one_name_s_sections_move_together_and_each_fill_has_its_fragment() {
    let data = [
        section(
            "app.o",
            ".data.cell",
            8,
            Fill::Initialized,
            Pieces::Whole,
            &[("cell", 0, 8)],
        ),
        section(
            "app.o",
            ".data.cell",
            4,
            Fill::Initialized,
            Pieces::Whole,
            &[("twin", 0, 4)],
        ),
        section(
            "app.o",
            ".bss.count",
            4,
            Fill::Zero,
            Pieces::Whole,
            &[("count", 0, 4)],
        ),
        section(
            "app.o",
            ".data.other",
            4,
            Fill::Initialized,
            Pieces::Whole,
            &[("other", 0, 4)],
        ),
    ];
    let symbols = [
        linked("cell", 0x5000, 8),
        linked("twin", 0x5008, 4),
        linked("count", 0x6000, 4),
        linked("other", 0x7000, 4),
    ];
    let selection = select(
        &[
            reached(0x5000, "a"),
            reached(0x5008, "b"),
            reached(0x6000, "a"),
        ],
        &symbols,
        &data,
    )
    .unwrap();
    assert_eq!(selection.objects.len(), 2);
    let cell = selection
        .objects
        .iter()
        .find(|object| object.section == ".data.cell")
        .unwrap();
    assert_eq!(cell.section_bytes, 12);
    assert_eq!(cell.symbols, ["cell", "twin"]);
    assert_eq!(cell.reached_by, ["a", "b"]);
    let placement = Placement {
        objects: selection.objects,
        ..Placement::default()
    };
    let selected = |section: &str| oer_tools_chip_render::parts::Selected {
        file: "app.o".into(),
        section: section.into(),
    };
    let strict = placement.strict();
    assert!(strict.code.is_empty());
    assert!(strict.constants.is_empty());
    assert_eq!(
        strict.data.into_iter().collect::<Vec<_>>(),
        [selected(".data.cell")]
    );
    assert_eq!(
        strict.zeroed.into_iter().collect::<Vec<_>>(),
        [selected(".bss.count")]
    );
    assert_eq!(placement.moved_bytes().unwrap(), 16);
    assert!(
        placement
            .linked()
            .render()
            .contains(".data.cell\tapp.o\tinitialized\t12")
    );
}

#[test]
fn one_selector_over_zero_filled_and_carried_sections_is_refused() {
    let data = [
        section(
            "app.o",
            ".data.mixed",
            8,
            Fill::Initialized,
            Pieces::Whole,
            &[("one", 0, 8)],
        ),
        section(
            "app.o",
            ".data.mixed",
            8,
            Fill::Zero,
            Pieces::Whole,
            &[("two", 0, 8)],
        ),
    ];
    let error = select(
        &[reached(0x8000, "handler")],
        &[linked("one", 0x8000, 8)],
        &data,
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("both zero-filled and not"), "{error}");
}

#[test]
fn an_address_no_symbol_names_stays_and_is_reported() {
    let data = [section(
        "app.o",
        ".data.cell",
        8,
        Fill::Initialized,
        Pieces::Whole,
        &[("cell", 0, 8)],
    )];
    let selection = select(
        &[reached(0x9000, "handler")],
        &[linked("cell", 0x5000, 8)],
        &data,
    )
    .unwrap();
    assert!(selection.objects.is_empty());
    let placement = Placement {
        unplaced: selection.unplaced,
        ..Placement::default()
    };
    assert!(placement.linked().render().contains("0x9000\thandler"));
    assert!(
        placement
            .linked()
            .summary()
            .contains("1 addresses no input section holds")
    );
}
