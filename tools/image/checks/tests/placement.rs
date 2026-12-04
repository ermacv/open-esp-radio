#![allow(clippy::unwrap_used, reason = "test code: a test may panic")]
//! The shared bootstrap script (`bootstrap/sections.x` of the checkout)
//! laid out by the pinned lld, and the placement check's verdict on its
//! output. The objects and the script that includes the shared one are held
//! in memory (memfds lld reads by their `/proc/<pid>/fd` paths), and lld
//! writes only its output, into a build directory of the test's own under
//! `CARGO_TARGET_TMPDIR`.

use std::{
    io::Write as _,
    path::{Path, PathBuf},
};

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

/// The test's own build directory `name`, empty.
fn build_directory(name: &str) -> PathBuf {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("placement")
        .join(name);
    if let Err(error) = std::fs::remove_dir_all(&directory) {
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
    }
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

/// `bytes` held in memory, and the path lld reads them by.
fn held(name: &str, bytes: &[u8]) -> (std::fs::File, String) {
    use std::os::fd::AsRawFd as _;
    let mut memory = std::fs::File::from(
        rustix::fs::memfd_create(name, rustix::fs::MemfdFlags::CLOEXEC).unwrap(),
    );
    memory.write_all(bytes).unwrap();
    let path = format!("/proc/{}/fd/{}", std::process::id(), memory.as_raw_fd());
    (memory, path)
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
        (".flash.tuning.reference", "reference", 32),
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
        "ENTRY(_start)\nMEMORY {{\n SRAM (rwx) : ORIGIN = {}, LENGTH = {}\n RODATA (r) : ORIGIN = 0x40000000, LENGTH = 64K\n ROTEXT (rx) : ORIGIN = 0x40010000, LENGTH = 64K\n PSRAM (rw) : ORIGIN = 0x50000000, LENGTH = 64K\n RETAINED (rw) : ORIGIN = 0x21000000, LENGTH = 256\n}}\n",
        SRAM.origin(),
        SRAM.length(),
    );
    let extra_script = extra.map_or_else(String::new, |(name, _)| {
        format!("SECTIONS {{ {name} : {{ *({name}) }} > RODATA }}")
    });
    let script = held(
        "fixture",
        format!("{memory}INCLUDE bootstrap/sections.x\n{extra_script}\n").as_bytes(),
    );
    let output = build_directory(name).join("bootstrap.elf");
    let linker_scripts =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../chips/family/platform/layout/linker");
    let result = std::process::Command::new(
        oer_tools_repository_toolchain::lld(oer_tools_os_process::Parent::test_owner()).unwrap(),
    )
    .arg("-L")
    .arg(linker_scripts)
    .arg("-T")
    .arg(&script.1)
    .args([
        "--defsym=MMU_PAGE_BYTES=4096",
        "--defsym=IMAGE_SEGMENT_HEADER_BYTES=32",
        "--defsym=FLASH_TUNING_REFERENCE_BYTES=32",
        "--defsym=RETAINED_ORIGIN=0x21000000",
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
            .contains("result=PASS")
    );
    let elf = oer_tools_analysis_elf::Elf::executable(&bytes).unwrap();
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
        (".flash.rodata.extra", SectionKind::ReadOnlyData, false),
        (".metadata", SectionKind::ReadOnlyData, true),
        (
            ".flash.tuning.reference.extra",
            SectionKind::ReadOnlyData,
            false,
        ),
        (".flash.tuning.reference", SectionKind::Text, false),
        (".flash.tuning.reference", SectionKind::Data, false),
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
