#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a test may panic"
)]
//! Every committed fixture of the unit tests (`fixtures/README.md`) is the
//! pinned toolchain's output for its sources today: each is rebuilt into
//! its own build directory and compared byte for byte, or, when it has
//! compressed sections, by its sections decompressed. When a fixture
//! differs, the build directory stays, to be copied over the committed one.

use std::path::{Path, PathBuf};
use std::process::Command;

use object::LittleEndian;
use object::elf::{FileHeader32, SHF_COMPRESSED, SHT_NOBITS, SectionFlags, SectionType};
use object::read::elf::{FileHeader, SectionHeader};
use oer_tools_repository_toolchain::Tool;

mod toolchain;

#[path = "../fixtures/catalog.rs"]
mod catalog;

use catalog::{Build as Recipe, FIXTURES, Fixture};
use toolchain::{Build, OnFailure};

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

/// The size of an ELF32 compression header (`Elf32_Chdr`): its format,
/// its uncompressed size and its uncompressed alignment.
const COMPRESSION_HEADER: usize = 12;

/// What a fixture's rebuild is compared by with the committed file. A
/// fixture without a compressed section is compared byte for byte. A
/// compressed section's bytes are deflate output, which depends on the zlib
/// the pinned LLD loads from the host (classic zlib and zlib-ng deflate the
/// same data differently, both correctly), so a fixture with one is compared
/// by its ELF header but the section header table's offset, its program
/// headers and its sections in order, each compressed one decompressed.
#[derive(PartialEq)]
enum Compared<'data> {
    Bytes(&'data [u8]),
    Sections {
        header: Vec<u8>,
        segments: &'data [u8],
        sections: Vec<Section<'data>>,
    },
}

/// A section as compared: everything of its header but its place in the
/// file, and its contents.
#[derive(PartialEq)]
struct Section<'data> {
    name: &'data [u8],
    kind: SectionType,
    flags: SectionFlags,
    address: u32,
    link: u32,
    info: u32,
    alignment: u32,
    entry_size: u32,
    contents: Contents<'data>,
}

#[derive(PartialEq)]
enum Contents<'data> {
    /// An uncompressed section: its size and its bytes (none for
    /// `SHT_NOBITS`).
    Stored { size: u32, bytes: &'data [u8] },
    /// A compressed section: its compression header and its bytes
    /// decompressed.
    Decompressed { header: &'data [u8], bytes: Vec<u8> },
}

/// `elf` as its comparison reads it (`Compared`).
fn compared(elf: &[u8]) -> Compared<'_> {
    let endian = LittleEndian;
    let header = FileHeader32::<LittleEndian>::parse(elf).unwrap();
    let table = header.sections(endian, elf).unwrap();
    if !table
        .iter()
        .any(|section| section.sh_flags(endian).contains(SHF_COMPRESSED))
    {
        return Compared::Bytes(elf);
    }
    let mut placeless = *header;
    placeless.e_shoff.set(endian, 0);
    let sections = table
        .iter()
        .map(|section| Section {
            name: table.section_name(endian, section).unwrap(),
            kind: section.sh_type(endian),
            flags: section.sh_flags(endian),
            address: section.sh_addr(endian),
            link: section.sh_link(endian),
            info: section.sh_info(endian),
            alignment: section.sh_addralign(endian),
            entry_size: section.sh_entsize(endian),
            contents: if section.sh_flags(endian).contains(SHF_COMPRESSED) {
                let (header, deflated) = section
                    .data(endian, elf)
                    .unwrap()
                    .split_at(COMPRESSION_HEADER);
                // ELFCOMPRESS_ZLIB: the one format `--compress-debug-sections=zlib` writes.
                assert_eq!(
                    header.get(..4),
                    Some(&1u32.to_le_bytes()[..]),
                    "a zlib section"
                );
                Contents::Decompressed {
                    header,
                    bytes: miniz_oxide::inflate::decompress_to_vec_zlib(deflated).unwrap(),
                }
            } else {
                Contents::Stored {
                    size: section.sh_size(endian),
                    bytes: if section.sh_type(endian) == SHT_NOBITS {
                        &[]
                    } else {
                        section.data(endian, elf).unwrap()
                    },
                }
            },
        })
        .collect();
    Compared::Sections {
        header: object::pod::bytes_of(&placeless).to_vec(),
        segments: object::pod::bytes_of_slice(header.program_headers(endian, elf).unwrap()),
        sections,
    }
}

#[test]
fn every_fixture_is_the_pinned_toolchains_build_of_its_sources() {
    let build = Build::new("stack-fixtures", OnFailure::Keep);
    let mut differ = Vec::new();
    for fixture in FIXTURES {
        let directory = build.case(fixture.name);
        let elf = built(fixture, &directory);
        let output = stripped(&elf, &directory);
        let rebuilt = std::fs::read(&output).unwrap();
        // `object` reads the headers in place: a heap copy, aligned as the
        // rebuild's bytes are.
        let committed = fixture.elf.to_vec();
        if compared(&rebuilt) != compared(&committed) {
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

/// The committed `writer-compressed`, linked with
/// `--compress-debug-sections=zlib`, in a heap copy, which `object` reads
/// in place.
fn writer_compressed() -> Vec<u8> {
    FIXTURES
        .iter()
        .find(|fixture| fixture.name == "writer-compressed")
        .unwrap()
        .elf
        .to_vec()
}

/// The deflate output of each compressed section of `elf`, in order.
fn deflated(elf: &[u8]) -> Vec<&[u8]> {
    let endian = LittleEndian;
    let header = FileHeader32::<LittleEndian>::parse(elf).unwrap();
    let table = header.sections(endian, elf).unwrap();
    table
        .iter()
        .filter(|section| section.sh_flags(endian).contains(SHF_COMPRESSED))
        .map(|section| {
            section
                .data(endian, elf)
                .unwrap()
                .get(COMPRESSION_HEADER..)
                .unwrap()
        })
        .collect()
}

/// `elf` with each compressed section deflated again from its
/// decompressed bytes, as `change` leaves them, at miniz's best level:
/// each written after the file's end with its compression header, and the
/// section header table moved behind them, so that every later offset
/// differs as when the host's zlib deflates them to other lengths.
fn deflated_again(elf: &[u8], change: impl Fn(&[u8], &mut Vec<u8>)) -> Vec<u8> {
    let endian = LittleEndian;
    let header = FileHeader32::<LittleEndian>::parse(elf).unwrap();
    let table = header.sections(endian, elf).unwrap();
    let mut file = elf.to_vec();
    let mut moved = table.iter().copied().collect::<Vec<_>>();
    for (section, moved) in table.iter().zip(&mut moved) {
        if !section.sh_flags(endian).contains(SHF_COMPRESSED) {
            continue;
        }
        let (compression, deflated) = section
            .data(endian, elf)
            .unwrap()
            .split_at(COMPRESSION_HEADER);
        let mut bytes = miniz_oxide::inflate::decompress_to_vec_zlib(deflated).unwrap();
        change(table.section_name(endian, section).unwrap(), &mut bytes);
        let start = file.len();
        file.extend_from_slice(compression);
        file.extend_from_slice(&miniz_oxide::deflate::compress_to_vec_zlib(&bytes, 10));
        moved.sh_offset.set(endian, u32::try_from(start).unwrap());
        moved.sh_size.set(
            endian,
            u32::try_from(file.len().checked_sub(start).unwrap()).unwrap(),
        );
    }
    file.resize(file.len().next_multiple_of(4), 0);
    let start = file.len();
    file.extend_from_slice(object::pod::bytes_of_slice(&moved));
    let (header, _) = object::pod::from_bytes_mut::<FileHeader32<LittleEndian>>(&mut file).unwrap();
    header.e_shoff.set(endian, u32::try_from(start).unwrap());
    file
}

#[test]
fn a_compressed_fixture_equals_its_sections_deflated_otherwise() {
    let committed = writer_compressed();
    let again = deflated_again(&committed, |_, _| {});
    // Every section's deflate output and the file's layout differ...
    let (before, after) = (deflated(&committed), deflated(&again));
    assert_eq!(before.len(), 5);
    assert_eq!(before.len(), after.len());
    for (before, after) in before.iter().zip(&after) {
        assert_ne!(before, after);
    }
    assert_ne!(committed.len(), again.len());
    // ...and the decompressed sections are the same build.
    assert!(compared(&again) == compared(&committed));
}

#[test]
fn a_compressed_fixture_differs_by_one_decompressed_byte() {
    let committed = writer_compressed();
    let unchanged = deflated_again(&committed, |_, _| {});
    let changed = deflated_again(&committed, |name, bytes| {
        if name == b".debug_info" {
            bytes[16] = bytes[16].wrapping_add(1);
        }
    });
    assert!(compared(&unchanged) == compared(&committed));
    assert!(compared(&changed) != compared(&committed));
}
