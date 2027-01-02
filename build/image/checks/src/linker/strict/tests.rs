use super::*;

fn requested(name: &str) -> Requested {
    Requested {
        name: name.into(),
        path: None,
        symbols: vec![name.into()],
        size: Offset::new(4),
    }
}

fn section(name: &str, symbols: &[&str], bytes: u64) -> InputSection {
    InputSection {
        file: "actual.o".into(),
        index: oer_analysis_elf::SectionIndex::new(1),
        name: name.into(),
        size: Offset::of_field("fixture size", bytes).unwrap(),
        fill: Fill::ReadOnly,
        pieces: Pieces::Whole,
        symbols: symbols
            .iter()
            .map(|name| InputSymbol {
                name: (*name).into(),
                offset: Offset::new(0),
                size: Offset::new(0),
            })
            .collect(),
    }
}

fn selected(file: &str, section: &str) -> oer_build_chip_render::parts::Selected {
    oer_build_chip_render::parts::Selected {
        file: file.into(),
        section: section.into(),
    }
}

#[test]
fn the_symbol_table_selects_unlikely_and_assembly_sections_without_guessing() {
    for name in [".text.unlikely.unrelated_name", ".assembly_body"] {
        let inputs = [section(name, &["strict", "co_resident"], 12)];
        let plan = Placement::select(&[requested("strict")], &inputs, 12).unwrap();
        assert_eq!(
            plan.strict().code.into_iter().collect::<Vec<_>>(),
            [selected("actual.o", name)]
        );
        assert_eq!(plan.functions[0].other_symbols, ["co_resident"]);
        assert!(plan.linked().render().contains("co_resident"));
        assert!(plan.linked().render().contains("whole input sections"));
    }
}

#[test]
fn shared_sections_are_counted_and_selected_once() {
    let inputs = [section(".assembly_body", &["first", "second"], 12)];
    let plan = Placement::select(&[requested("first"), requested("second")], &inputs, 12).unwrap();
    assert_eq!(plan.strict().code.len(), 1);
    assert_eq!(plan.functions.len(), 2);
    assert_eq!(plan.functions[0].other_symbols, ["second"]);
}

#[test]
fn equally_named_sections_in_one_object_are_all_budgeted_and_reported() {
    let first = section(".assembly_body", &["strict"], 4);
    let mut second = section(".assembly_body", &["neighbour"], 8);
    second.index = oer_analysis_elf::SectionIndex::new(2);
    let inputs = [first, second];
    assert!(Placement::select(&[requested("strict")], &inputs, 11).is_err());
    let plan = Placement::select(&[requested("strict")], &inputs, 12).unwrap();
    assert_eq!(plan.functions[0].section_bytes, 12);
    assert_eq!(plan.functions[0].other_symbols, ["neighbour"]);
}

#[test]
fn unsupported_symbol_and_selector_names_fail_naming_the_function() {
    for name in [
        "bad*",
        "bad?",
        "bad[0]",
        "bad]",
        "bad\\escape",
        "bad\"quote",
        "bad(name)",
        "bad;command",
        "bad name",
    ] {
        let error = Placement::select(&[requested(name)], &[section(".code", &[name], 4)], 64)
            .unwrap_err()
            .to_string();
        assert!(error.contains(name), "{error}");
        assert!(error.contains("escaping"), "{error}");
    }
    for name in [".text.*", ".text[0]"] {
        let error = Placement::select(&[requested("strict")], &[section(name, &["strict"], 4)], 64)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("strict") && error.contains("escaping"),
            "{error}"
        );
    }
}

#[test]
fn no_strict_functions_select_nothing_even_without_free_sram() {
    let plan = Placement::select(&[], &[section(".text", &["ordinary"], 4)], 0).unwrap();
    assert!(plan.strict().code.is_empty());
    assert_eq!(
        plan.linked().summary(),
        "strict code placed by the image linker: 0 functions, 0 bytes\n\
         strict data placed by the image linker: 0 input sections, 0 bytes; \
         0 addresses no input section holds\n"
    );
}

#[test]
fn the_whole_section_must_fit_before_a_second_link() {
    let error = Placement::select(
        &[requested("strict")],
        &[section(
            ".text.unlikely",
            &["strict", "larger_neighbour"],
            20,
        )],
        19,
    )
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("20 bytes") && error.contains("19 bytes") && error.contains("short by 1"),
        "{error}"
    );
}

#[test]
fn missing_and_ambiguous_definitions_are_errors() {
    let inputs = [section(".code", &["strict"], 4)];
    assert!(
        Placement::select(&[requested("missing")], &inputs, 64)
            .unwrap_err()
            .to_string()
            .contains("missing")
    );
    let mut duplicate = inputs[0].clone();
    duplicate.file = "second.o".into();
    assert!(
        Placement::select(&[requested("strict")], &[inputs[0].clone(), duplicate], 64)
            .unwrap_err()
            .to_string()
            .contains("2 defining input sections")
    );
}

#[test]
fn malformed_selection_metadata_is_not_silently_ignored() {
    let fs = oer_host_os_files::Memory::new();
    let directory = Path::new("/target/image");
    // No record is no placement.
    assert!(
        Placement::read(&fs, directory)
            .unwrap()
            .functions
            .is_empty()
    );
    fs.put(&directory.join(PLACEMENT), b"not a placement record")
        .unwrap();
    assert!(Placement::read(&fs, directory).is_err());
    fs.put(&directory.join(PLACEMENT), &[0xff]).unwrap();
    assert!(Placement::read(&fs, directory).is_err());
}

#[test]
fn a_link_part_selects_its_placement_exactly() {
    let inputs = [section(".assembly_body", &["strict"], 12)];
    let plan = Placement::select(&[requested("strict")], &inputs, 12).unwrap();
    let part = "  .strict.text :\n  {\n    \"actual.o\"(\".assembly_body\");\n  } > SRAM\n";
    assert!(plan.selected_by(part.as_bytes()));
    // Another selection, none, or bytes that are no text.
    assert!(!plan.selected_by(part.replace("actual.o", "other.o").as_bytes()));
    assert!(!plan.selected_by(b"STACK_HART0_BYTES = 0x4000;\n"));
    assert!(!plan.selected_by(&[0xff]));
    assert!(Placement::default().selected_by(b"STACK_HART0_BYTES = 0x4000;\n"));
}
