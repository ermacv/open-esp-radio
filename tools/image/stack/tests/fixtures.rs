#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a test may panic"
)]
//! Every committed fixture of the unit tests (`fixtures/README.md`) is the
//! pinned toolchain's output for its sources today: each is rebuilt into
//! its own build directory and compared byte for byte. When a fixture
//! differs, the build directory stays, to be copied over the committed one.

use std::path::{Path, PathBuf};
use std::process::Command;

use oer_tools_repository_toolchain::Tool;

mod toolchain;

#[path = "../fixtures/catalog.rs"]
mod catalog;

use catalog::{Build as Recipe, FIXTURES, Fixture};
use oer_tools_test_build_directory::{Build, OnFailure};

/// The source `name` of `fixture`.
fn source<'a>(fixture: &'a Fixture, name: &str) -> &'a str {
    fixture
        .sources
        .iter()
        .find(|(file, _)| *file == name)
        .unwrap()
        .1
}

/// `fixture` built in `directory`, with every debug section: the ELF's path.
fn built(fixture: &Fixture, directory: &Path) -> PathBuf {
    match fixture.build {
        Recipe::Program { optimization, link } => {
            toolchain::program_elf(directory, source(fixture, "main.rs"), optimization, link)
        }
        Recipe::Library {
            debuginfo,
            library,
            program,
        } => {
            toolchain::run(
                toolchain::rustc(directory)
                    .args(["--crate-type", "rlib", "--crate-name", library])
                    .args(["-C", "opt-level=s", "-C", "codegen-units=4"])
                    .args(["-C", &format!("debuginfo={debuginfo}")])
                    .arg("--out-dir")
                    .arg(directory)
                    .arg("-"),
                source(fixture, "shared.rs").as_bytes(),
            );
            let output = directory.join("main.elf");
            let mut library_path = std::ffi::OsString::from(format!("{library}="));
            library_path.push(directory.join(format!("lib{library}.rlib")));
            toolchain::run(
                toolchain::rustc(directory)
                    .args(["--crate-type", "bin", "--crate-name", program])
                    .args(["-C", "opt-level=s", "-C", "codegen-units=4"])
                    .args(["-C", "debuginfo=2"])
                    .arg("--extern")
                    .arg(library_path)
                    .args(toolchain::linked(&[]))
                    .arg("-o")
                    .arg(&output)
                    .arg("-"),
                source(fixture, "main.rs").as_bytes(),
            );
            output
        }
        Recipe::Ir { entry } => {
            let object = directory.join("main.o");
            toolchain::run(
                Command::new(llc())
                    .args(["-O2", "-mattr=+m,+a,+f,+c", "-stack-size-section"])
                    .args(["-filetype=obj", "-o"])
                    .arg(&object)
                    .arg("-"),
                source(fixture, "main.ll").as_bytes(),
            );
            let output = directory.join("main.elf");
            toolchain::run(
                Command::new(
                    oer_tools_repository_toolchain::lld(oer_tools_os_process::Parent::test_owner())
                        .unwrap(),
                )
                .args(["--emit-relocs", "-e", entry, "-o"])
                .arg(&output)
                .arg(&object),
                b"",
            );
            output
        }
    }
}

/// The pinned `llc`, beside the toolchain's other LLVM tools.
fn llc() -> PathBuf {
    Path::new(&toolchain::program(Tool::LlvmObjcopy))
        .with_file_name(format!("llc{}", std::env::consts::EXE_SUFFIX))
}

/// The debug sections the analysis reads: every section gimli's `Dwarf`
/// loads but `.debug_aranges`, which no code of this repository reads
/// (addr2line, which the symbolizer runs, finds the same units from their
/// own ranges without it). `.debug_frame`, the other section the
/// toolchain writes, is read by nothing: frames come from `.stack_sizes`.
const READ: &[&str] = &[
    ".debug_abbrev",
    ".debug_addr",
    ".debug_info",
    ".debug_line",
    ".debug_line_str",
    ".debug_loc",
    ".debug_loclists",
    ".debug_ranges",
    ".debug_rnglists",
    ".debug_str",
    ".debug_str_offsets",
    ".debug_types",
];

/// `elf` without the debug sections the analysis does not read and
/// without the relocations of every debug section (the tests read debug
/// sections as linked), by the pinned `llvm-objcopy`, into `directory`:
/// the fixture's path.
fn stripped(elf: &Path, directory: &Path) -> PathBuf {
    let bytes = std::fs::read(elf).unwrap();
    let file = oer_tools_analysis_elf::Elf::parse(&bytes).unwrap();
    let names: Vec<&str> = file.sections().map(|section| section.name).collect();
    // A relocation section goes before the section it relocates.
    let removed: Vec<String> = names
        .iter()
        .filter(|name| name.starts_with(".rela.debug_"))
        .chain(
            names
                .iter()
                .filter(|name| name.starts_with(".debug_") && !READ.contains(name)),
        )
        .map(|name| format!("--remove-section={name}"))
        .collect();
    let output = directory.join("fixture.elf");
    toolchain::run(
        Command::new(toolchain::program(Tool::LlvmObjcopy))
            .args(&removed)
            .arg(elf)
            .arg(&output),
        b"",
    );
    output
}

#[test]
fn every_fixture_is_the_pinned_toolchains_build_of_its_sources() {
    let build = Build::new(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")),
        "stack-fixtures",
        OnFailure::Keep,
    );
    let mut differ = Vec::new();
    for fixture in FIXTURES {
        let directory = build.case(fixture.name);
        let elf = built(fixture, &directory);
        let output = stripped(&elf, &directory);
        if std::fs::read(&output).unwrap() != fixture.elf {
            differ.push(format!(
                "cp {} tools/image/stack/fixtures/{}/fixture.elf",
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
