#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a test may panic"
)]
//! The shared bootstrap script (`bootstrap/sections.x`, with the flash
//! sections it includes) laid out by the pinned lld, and the placement
//! check's verdict on its output. The scripts are the checkout's, taken at
//! compile time; they, the objects and the script that includes them are
//! held in memory (memfds lld reads by their `/proc/<pid>/fd` paths), and
//! lld writes only its output, into a build directory of this process
//! under `CARGO_TARGET_TMPDIR`.

mod build;

use build::{Build, OnFailure, held};

use object::write::{Object as Writer, Relocation, Symbol, SymbolSection};
use object::{
    Architecture, BinaryFormat, Endianness, RelocationFlags, SectionKind, SymbolFlags, SymbolKind,
    SymbolScope,
};
use oer_chips_family_facts::Region;
use oer_tools_image_checks::placement::bootstrap;

const SRAM: Region = match Region::new(0x2f00_0000, 0x1000) {
    Ok(region) => region,
    Err(_) => panic!("valid region"),
};
const FLASH: Region = match Region::new(0x40000000, 0x20000) {
    Ok(region) => region,
    Err(_) => panic!("valid region"),
};

/// The shared bootstrap script with the flash sections it includes, both
/// from the checkout at compile time, each a memfd lld reads: the script's
/// path, and the memfds, which must live while lld runs.
fn shared_script() -> (String, [(std::fs::File, String); 2]) {
    let flash = held(
        "flash-sections",
        include_str!("../../../../chips/family/platform/layout/linker/bootstrap/flash-sections.x")
            .as_bytes(),
    );
    let include = "INCLUDE \"bootstrap/flash-sections.x\"\n";
    let sections =
        include_str!("../../../../chips/family/platform/layout/linker/bootstrap/sections.x");
    assert_eq!(sections.matches(include).count(), 1);
    let sections = held(
        "sections",
        sections
            .replace(include, &format!("INCLUDE \"{}\"\n", flash.1))
            .as_bytes(),
    );
    (sections.1.clone(), [sections, flash])
}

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
    let entry = held("entry", &entry.write().unwrap());

    let mut dependency = make();
    let code = dependency.add_section(
        Vec::new(),
        b".text.dependency_helper".to_vec(),
        SectionKind::Text,
    );
    dependency.append_section_data(code, &0x00008067_u32.to_le_bytes(), 4);
    dependency.add_symbol(symbol("dependency_helper", SymbolSection::Section(code), 4));
    for (section, name, size) in [
        (".rodata.dependency_constant", "dependency_constant", 4),
        (".psram.runtime.payload", "payload", 32),
        (".flash_tuning.reference", "reference", 32),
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
    if let Some((name, kind)) = extra {
        let section = dependency.add_section(Vec::new(), name.as_bytes().to_vec(), kind);
        dependency.append_section_data(section, &[0x13, 0, 0, 0], 4);
    }
    let dependency = held("dependency", &dependency.write().unwrap());

    let memory = format!(
        "ENTRY(_start)\nMEMORY {{\n SRAM (rwx) : ORIGIN = {}, LENGTH = {}\n FLASH_XIP (rx) : ORIGIN = 0x40000000, LENGTH = 128K\n PSRAM (rw) : ORIGIN = 0x50000000, LENGTH = 64K\n RETAINED (rw) : ORIGIN = 0x21000000, LENGTH = 256\n}}\n",
        SRAM.origin(),
        SRAM.length(),
    );
    let extra_script = extra.map_or_else(String::new, |(name, _)| {
        format!("SECTIONS {{ {name} : {{ *({name}) }} > FLASH_XIP }}")
    });
    let (shared, _held) = shared_script();
    let script = held(
        "fixture",
        format!("{memory}INCLUDE \"{shared}\"\n{extra_script}\n").as_bytes(),
    );
    let build = Build::new(&format!("placement-{name}"), OnFailure::Remove);
    let output = build.case("link").join("bootstrap.elf");
    let result = std::process::Command::new(
        oer_tools_repository_toolchain::lld(oer_tools_os_process::Parent::test_owner()).unwrap(),
    )
    .current_dir(build::root())
    .arg("-T")
    .arg(&script.1)
    .args([
        "--defsym=MMU_PAGE_BYTES=4096",
        "--defsym=IMAGE_SEGMENT_HEADER_BYTES=32",
        "--defsym=FLASH_TUNING_REFERENCE_BYTES=32",
        "--defsym=FLASH_TUNING_PAGE_BYTES=4096",
        "--defsym=ENTRY_LOOP_STEP_BYTES=4",
        "--defsym=IMAGE_SEGMENT_ALIGNMENT_BYTES=4",
        "--defsym=STACK_ALIGNMENT_BYTES=16",
        "--defsym=RETAINED_ORIGIN=0x21000000",
        "--defsym=BOOT_STAGE_WORD=0x210000fc",
    ])
    .arg(format!("--defsym=SECOND_STAGE_LOADER_START={}", SRAM.end()))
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
    assert!(
        bootstrap(SRAM, FLASH, &bytes)
            .unwrap()
            .render()
            .contains("result=PASS")
    );
    let elf = oer_tools_analysis_riscv_program::rv32::executable(&bytes).unwrap();
    for name in ["_start", "dependency_helper", "dependency_constant"] {
        let symbol = elf.symbol(name).unwrap();
        assert!(
            SRAM.contains_range(symbol.address, symbol.address.saturating_add(symbol.size)),
            "{name}"
        );
    }
    for name in ["payload", "reference"] {
        assert!(
            !SRAM.contains_range(
                elf.symbol(name).unwrap().address,
                elf.symbol(name).unwrap().address.saturating_add(1)
            ),
            "{name}"
        );
    }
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
        let result = bootstrap(SRAM, FLASH, &bytes);
        assert_eq!(result.is_ok(), allowed, "{name} {kind:?}: {result:?}");
        if let Err(error) = result {
            assert!(error.to_string().contains(name), "{error}");
        }
    }
}
