//! The S31's bootstrap script (`bootstrap.x`, with the module's part it
//! includes) laid out by the pinned lld, and the placement check's verdict
//! on its output. The scripts are the checkout's generated ones, taken at
//! compile time; they and the objects are held in memory (memfds lld reads
//! by their `/proc/<pid>/fd` paths), and lld writes only its output, into a
//! build directory of this process under `CARGO_TARGET_TMPDIR`.

#[expect(dead_code, reason = "this test uses the parts it needs")]
mod build;

use build::{Build, OnFailure, held};

use object::write::{Object as Writer, Relocation, Symbol, SymbolSection};
use object::{
    Architecture, BinaryFormat, Endianness, RelocationFlags, SectionKind, SymbolFlags, SymbolKind,
    SymbolScope,
};
use oer_build_chip_facts::Region;
use oer_build_image_checks::placement::bootstrap;

/// The bootstrap's SRAM and flash text, as its script lays them out.
fn regions() -> (Region, Region) {
    let (layout, _) = oer_build_chip_render::StagedLayout::tracked("esp32s31").unwrap();
    (layout.bootstrap_sram, layout.bootstrap_flash_text)
}

/// The S31's bootstrap script with the module's part it includes, both
/// rendered from the facts, each a memfd lld reads: the script's
/// path, and the memfds, which must live while lld runs.
fn shared_script() -> (String, [(std::fs::File, String); 2]) {
    let (scripts, _) = oer_build_chip_render::script::tracked("esp32s31").unwrap();
    let module = held("module", scripts.module.as_bytes());
    let include = "INCLUDE \"module.x\"\n";
    let entry = scripts.bootstrap;
    assert_eq!(entry.matches(include).count(), 1);
    let entry = held(
        "bootstrap",
        entry
            .replace(include, &format!("INCLUDE \"{}\"\n", module.1))
            .as_bytes(),
    );
    (entry.1.clone(), [entry, module])
}

/// The description of a text, which each of the two objects has.
const TEXT: &[u8] = b"alike";

/// Two objects model an entry calling an out-of-line dependency, linked
/// through the shared script, which needs no annotation. Constants, explicit
/// flash inputs and the `extra` section exercise it. The linked ELF's bytes.
fn linked(name: &str, extra: Option<(&str, SectionKind)>) -> Vec<u8> {
    let make = || Writer::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let mut entry = make();
    let code = entry.add_section(Vec::new(), b".text.entry".to_vec(), SectionKind::Text);
    // auipc ra, 0; jalr ra, 0(ra); ret
    for word in [0x00000097_u32, 0x000080e7, 0x00008067] {
        entry.append_section_data(code, &word.to_le_bytes(), 4);
    }
    let symbol = |name: &str, section, size| Symbol {
        name: name.as_bytes().to_vec(),
        value: 0,
        size,
        kind: SymbolKind::Text,
        scope: SymbolScope::Linkage,
        weak: false,
        section,
        flags: SymbolFlags::None,
    };
    entry.add_symbol(symbol("_start", SymbolSection::Section(code), 12));
    let (facts, _) = oer_build_chip_facts::tracked::facts("esp32s31").unwrap();
    let alignment = facts.interrupts.unwrap().mtvec_alignment_bytes;
    let trap = entry.add_section(Vec::new(), b".trap.entry".to_vec(), SectionKind::Text);
    entry.append_section_data(trap, &0x00008067_u32.to_le_bytes(), alignment.into());
    entry.add_symbol(symbol("_bootstrap_trap", SymbolSection::Section(trap), 4));
    let helper = entry.add_symbol(symbol("dependency_helper", SymbolSection::Undefined, 0));
    entry
        .add_relocation(
            code,
            Relocation {
                offset: 0,
                symbol: helper,
                addend: 0,
                flags: RelocationFlags::Elf {
                    r_type: object::elf::R_RISCV_CALL_PLT,
                },
            },
        )
        .unwrap();
    let text = |object: &mut Writer<'_>, name: &str| {
        let section =
            object.add_section(Vec::new(), b".oer.text".to_vec(), SectionKind::ReadOnlyData);
        object.append_section_data(section, TEXT, 1);
        object.add_symbol(Symbol {
            kind: SymbolKind::Data,
            ..symbol(name, SymbolSection::Section(section), TEXT.len() as u64)
        });
    };
    text(&mut entry, "text_of_entry");
    let entry = held("entry", &entry.write().unwrap());

    let mut dependency = make();
    let code = dependency.add_section(
        Vec::new(),
        b".text.dependency_helper".to_vec(),
        SectionKind::Text,
    );
    dependency.append_section_data(code, &0x00008067_u32.to_le_bytes(), 4);
    dependency.add_symbol(symbol("dependency_helper", SymbolSection::Section(code), 4));
    // The flash timing sweep's reference is as long as its facts say.
    let (layout, _) = oer_build_chip_render::StagedLayout::tracked("esp32s31").unwrap();
    let reference = layout.flash_tuning_reference_bytes as usize;
    for (section, name, size) in [
        (".rodata.dependency_constant", "dependency_constant", 4),
        (".psram.runtime.payload", "payload", 32),
        (".flash_tuning.reference", "reference", reference),
    ] {
        let section = dependency.add_section(
            Vec::new(),
            section.as_bytes().to_vec(),
            SectionKind::ReadOnlyData,
        );
        dependency.append_section_data(section, &vec![0x31; size], 4);
        dependency.add_symbol(Symbol {
            kind: SymbolKind::Data,
            ..symbol(name, SymbolSection::Section(section), size as u64)
        });
    }
    text(&mut dependency, "text_of_dependency");
    if let Some((name, kind)) = extra {
        let section = dependency.add_section(Vec::new(), name.as_bytes().to_vec(), kind);
        dependency.append_section_data(section, &[0x13, 0, 0, 0], 4);
    }
    let dependency = held("dependency", &dependency.write().unwrap());

    let extra_script = extra.map_or_else(String::new, |(name, _)| {
        format!("SECTIONS {{ {name} : {{ *({name}) }} > FLASH_XIP }}")
    });
    let (shared, _held) = shared_script();
    let extra_script = held("extra", extra_script.as_bytes());
    let build = Build::new(&format!("placement-{name}"), OnFailure::Remove);
    let output = build.case("link").join("bootstrap.elf");
    let result = std::process::Command::new(
        oer_build_repository_toolchain::lld(oer_host_os_process::Parent::test_owner()).unwrap(),
    )
    .current_dir(build::root())
    .args([
        "-T",
        &shared,
        "-T",
        &extra_script.1,
        "--orphan-handling=error",
    ])
    .arg(&entry.1)
    .arg(&dependency.1)
    .arg("-o")
    .arg(&output)
    .output()
    .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    std::fs::read(&output).unwrap()
}

#[test]
fn the_bootstrap_script_places_out_of_line_code_and_constants_in_sram() {
    let bytes = linked("sram", None);
    let (sram, flash) = regions();
    assert!(
        bootstrap(sram, flash, &bytes)
            .unwrap()
            .render()
            .contains("result=PASS")
    );
    let elf = oer_analysis_riscv_program::rv32::executable(&bytes).unwrap();
    for name in ["_start", "dependency_helper", "dependency_constant"] {
        let symbol = elf.symbol(name).unwrap();
        assert!(
            sram.contains_range(symbol.address, symbol.address.saturating_add(symbol.size)),
            "{name}"
        );
    }
    for name in ["payload", "reference"] {
        assert!(
            !sram.contains_range(
                elf.symbol(name).unwrap().address,
                elf.symbol(name).unwrap().address.saturating_add(1)
            ),
            "{name}"
        );
    }
}

/// A text's number is its place in the section of texts, which takes no memory of the image: two
/// alike texts have two numbers, and none is zero. The word of the table's name is loaded.
#[test]
fn the_texts_lie_in_the_elf_alone_and_each_has_a_number_of_its_own() {
    let bytes = linked("texts", None);
    let elf = oer_analysis_riscv_program::rv32::executable(&bytes).unwrap();
    let section = elf.section_by_name(".oer.text").unwrap();
    assert!(!section.allocated);
    assert_eq!(section.data, [&[0][..], TEXT, TEXT].concat());
    assert_eq!(elf.address("text_of_entry"), Some(1));
    assert_eq!(elf.address("text_of_dependency"), Some(6));
    let (sram, _) = regions();
    let name = elf.address("__texts_name").unwrap();
    assert!(sram.contains_range(name, name + 4));
}

/// The chain of the memory attributes ends the bootstrap's window at the symbol: every octet of the
/// image there lies below it, the last of them are its own filling, and it is a bound that an
/// address CSR keeps.
#[test]
fn the_image_ends_in_the_flash_s_window_on_a_bound_of_the_memory_attributes() {
    let bytes = linked("flash-end", None);
    let elf = oer_analysis_riscv_program::rv32::executable(&bytes).unwrap();
    let (_, flash) = regions();
    let end = elf.address("__bootstrap_flash_end").unwrap();
    let ends = elf
        .sections()
        .filter(|section| {
            section.allocated && flash.contains_range(section.address, section.address)
        })
        .map(|section| section.address + u64::try_from(section.data.len()).unwrap())
        .max();
    assert_eq!(ends, Some(end));
    let (facts, _) = oer_build_chip_facts::tracked::facts("esp32s31").unwrap();
    assert!(end.is_multiple_of(facts.pma.unwrap().granule.into()));
}

#[test]
fn flash_data_requires_an_exact_allowlisted_section_and_never_allows_code_or_writes() {
    for (case, (name, kind, allowed)) in [
        (".unrecognized_constant", SectionKind::ReadOnlyData, false),
        (".payload.rodata.extra", SectionKind::ReadOnlyData, false),
        (".metadata", SectionKind::ReadOnlyData, true),
        (
            ".flash_tuning.reference.extra",
            SectionKind::ReadOnlyData,
            false,
        ),
        (".flash_tuning.reference", SectionKind::Text, false),
        (".flash_tuning.reference", SectionKind::Data, false),
        (".metadata", SectionKind::Text, false),
        (".metadata", SectionKind::Data, false),
    ]
    .into_iter()
    .enumerate()
    {
        let bytes = linked(&format!("flash-{case}"), Some((name, kind)));
        let (sram, flash) = regions();
        let result = bootstrap(sram, flash, &bytes);
        assert_eq!(result.is_ok(), allowed, "{name} {kind:?}: {result:?}");
        if let Err(error) = result {
            assert!(error.to_string().contains(name), "{error}");
        }
    }
}
