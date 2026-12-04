#![allow(clippy::unwrap_used, reason = "test code: a test may panic")]
//! Every committed fixture of the unit tests (`fixtures/README.md`) is the
//! pinned toolchain's output today: each is rebuilt into its own build
//! directory under `CARGO_TARGET_TMPDIR` and compared byte for byte. A
//! source reaches rustc on its standard input, an object lld links is held
//! in memory (a memfd lld reads by its `/proc/<pid>/fd` path), and each
//! program writes only its output there. A fixture that differs stays built
//! there, to be copied over the committed one.

use std::{
    ffi::OsString,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use object::write::{Object as Writer, Relocation, Symbol, SymbolSection};
use object::{
    Architecture, BinaryFormat, Endianness, RelocationFlags, SectionKind, SymbolFlags, SymbolKind,
    SymbolScope,
};
use oer_tools_os_process::Parent;
use oer_tools_repository_toolchain::Tool;

/// The SRAM of the placement unit tests' `bootstrap` check.
const SRAM: (u32, u32) = (0x2f00_0000, 0x1000);

/// The build directory `name`, empty.
fn build_directory(name: &str) -> PathBuf {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("checks-fixtures")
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

/// The pinned program `tool`.
fn program(tool: Tool) -> OsString {
    oer_tools_repository_toolchain::program(Parent::test_owner(), tool).unwrap()
}

/// The pinned LLD.
fn lld() -> PathBuf {
    oer_tools_repository_toolchain::lld(Parent::test_owner()).unwrap()
}

/// Run `command` in `directory` with `input` on its standard input; it must
/// succeed.
fn run(command: &mut Command, directory: &Path, input: &[u8]) {
    let mut child = command
        .current_dir(directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{command:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The pinned rustc for RV32 at edition 2024 with debug information, the
/// source on its standard input. `directory` and the toolchain's sysroot
/// are remapped, so neither the build directory's path nor the toolchain's
/// place on this machine is in its output.
fn rustc(directory: &Path) -> Command {
    let sysroot = Command::new(program(Tool::Rustc))
        .args(["--print", "sysroot"])
        .output()
        .unwrap();
    assert!(sysroot.status.success());
    let sysroot = String::from_utf8(sysroot.stdout).unwrap();
    let mut build = OsString::from("--remap-path-prefix=");
    build.push(directory);
    build.push("=/build");
    let mut command = Command::new(program(Tool::Rustc));
    command
        .args(["--edition=2024", "--target=riscv32imafc-unknown-none-elf"])
        .args(["-Cdebuginfo=2", "-Cpanic=abort"])
        .arg(build)
        .arg(format!("--remap-path-prefix={}=/sysroot", sysroot.trim()));
    command
}

/// `inlined-section`: the runtime's `entry` with the critical-section
/// shim inlined into it, at opt-level 3, linked at 0x1000.
fn inlined_section(directory: &Path) -> PathBuf {
    let object = directory.join("lib.o");
    run(
        rustc(directory)
            .args([
                "--crate-type=lib",
                "--crate-name=oer_chips_family_platform_runtime",
            ])
            .args(["--emit=obj", "-Copt-level=3", "-o"])
            .arg(&object)
            .arg("-"),
        directory,
        include_str!("../fixtures/inlined-section/lib.rs").as_bytes(),
    );
    let output = directory.join("main.elf");
    run(
        Command::new(lld())
            .args(["-m", "elf32lriscv", "--image-base=0", "--entry=0x1000"])
            .args(["-Ttext=0x1000", "-o"])
            .arg(&output)
            .arg(&object),
        directory,
        b"",
    );
    output
}

/// `type-identities`: types of one name in two modules, a generic over
/// each and two instances of an async function, at opt-level 1.
fn type_identities(directory: &Path) -> PathBuf {
    let output = directory.join("main.elf");
    run(
        rustc(directory)
            .args(["--crate-type=bin", "--crate-name=fixture", "-Copt-level=1"])
            .args(["-Clink-arg=--entry=keep", "-o"])
            .arg(&output)
            .arg("-"),
        directory,
        include_str!("../fixtures/type-identities/main.rs").as_bytes(),
    );
    output
}

/// `cached-callee`: two objects model an entry calling an out-of-line
/// dependency, linked by a script of the old layout, which annotates only
/// the entry, so the callee and its constant stay cached.
fn cached_callee(directory: &Path) -> PathBuf {
    let make = || Writer::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let mut entry = make();
    let code = entry.add_section(Vec::new(), b".rwtext.entry".to_vec(), SectionKind::Text);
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
    let input = held("entry.o", &entry.write().unwrap());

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
            ..symbol(
                name,
                SymbolSection::Section(section),
                u64::try_from(size).unwrap(),
            )
        });
    }
    let other = held("dependency.o", &dependency.write().unwrap());

    let (origin, length) = SRAM;
    let script = held(
        "fixture.x",
        format!(
            "ENTRY(_start)\nMEMORY {{\n SRAM (rwx) : ORIGIN = {origin}, LENGTH = {length}\n RODATA (r) : ORIGIN = 0x40000000, LENGTH = 64K\n ROTEXT (rx) : ORIGIN = 0x40010000, LENGTH = 64K\n PSRAM (rw) : ORIGIN = 0x50000000, LENGTH = 64K\n RETAINED (rw) : ORIGIN = 0x21000000, LENGTH = 256\n}}\nSECTIONS {{ .rwtext : {{ *(.rwtext*) }} > SRAM\n .text : {{ *(.text*) }} > ROTEXT\n .rodata : {{ *(.rodata*) }} > RODATA\n .flash.rodata : {{ *(.psram.runtime.payload) *(.flash.tuning.reference) }} > RODATA }}\n"
        )
        .as_bytes(),
    );
    let output = directory.join("main.elf");
    run(
        Command::new(lld())
            .arg("-T")
            .arg(&script.1)
            .args([
                "--defsym=MMU_PAGE_BYTES=4096",
                "--defsym=IMAGE_SEGMENT_HEADER_BYTES=32",
                "--defsym=FLASH_TUNING_REFERENCE_BYTES=32",
                "--defsym=RETAINED_ORIGIN=0x21000000",
            ])
            .arg(format!(
                "--defsym=SECOND_STAGE_LOADER_START={}",
                u64::from(origin).checked_add(u64::from(length)).unwrap()
            ))
            .arg(&input.1)
            .arg(&other.1)
            .arg("-o")
            .arg(&output),
        directory,
        b"",
    );
    output
}

/// One fixture: its directory's name, its build into a build directory, and
/// the debug sections its test reads (every other one is removed).
struct Fixture {
    name: &'static str,
    build: fn(&Path) -> PathBuf,
    debug: &'static [&'static str],
    committed: &'static [u8],
}

const FIXTURES: [Fixture; 3] = [
    Fixture {
        name: "cached-callee",
        build: cached_callee,
        debug: &[],
        committed: include_bytes!("../fixtures/cached-callee/fixture.elf"),
    },
    Fixture {
        name: "inlined-section",
        build: inlined_section,
        debug: &[".debug_abbrev", ".debug_info", ".debug_line", ".debug_str"],
        committed: include_bytes!("../fixtures/inlined-section/fixture.elf"),
    },
    Fixture {
        name: "type-identities",
        build: type_identities,
        debug: &[".debug_abbrev", ".debug_info", ".debug_line", ".debug_str"],
        committed: include_bytes!("../fixtures/type-identities/fixture.elf"),
    },
];

/// `elf` without the debug sections `fixture` does not keep, by the pinned
/// `llvm-objcopy`, into `directory`: the fixture's path.
fn stripped(fixture: &Fixture, elf: &Path, directory: &Path) -> PathBuf {
    let bytes = std::fs::read(elf).unwrap();
    let file = oer_tools_analysis_elf::Elf::parse(&bytes).unwrap();
    let removed: Vec<String> = file
        .sections()
        .map(|section| section.name)
        .filter(|name| name.starts_with(".debug_") && !fixture.debug.contains(name))
        .map(|name| format!("--remove-section={name}"))
        .collect();
    let output = directory.join("fixture.elf");
    run(
        Command::new(program(Tool::LlvmObjcopy))
            .args(&removed)
            .arg(elf)
            .arg(&output),
        directory,
        b"",
    );
    output
}

#[test]
fn every_fixture_is_the_pinned_toolchains_build() {
    let mut differ = Vec::new();
    for fixture in &FIXTURES {
        let directory = build_directory(fixture.name);
        let elf = (fixture.build)(&directory);
        let output = stripped(fixture, &elf, &directory);
        if std::fs::read(&output).unwrap() != fixture.committed {
            differ.push(format!(
                "cp {} tools/image/checks/fixtures/{}/fixture.elf",
                output.display(),
                fixture.name
            ));
        }
    }
    assert!(
        differ.is_empty(),
        "fixtures differ from the toolchain's build (fixtures/README.md):\n{}",
        differ.join("\n")
    );
}
