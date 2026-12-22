#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a test may panic"
)]
//! The strict placement laid out by the pinned lld through the link's part
//! (`oer_build_chip_render::parts::link`): two handlers of one interrupt
//! level, which the interrupt check places as strict code, both move into
//! SRAM. The pinned rustc compiles the fixture from its standard input
//! into a build directory of this process under `CARGO_TARGET_TMPDIR`; lld
//! links that output, and the test reads it to select the sections. The
//! archive, the link script and the part are held in memory (memfds lld reads by their `/proc/<pid>/fd` paths), and
//! lld writes only its output there.

use std::{
    ffi::OsString,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

mod build;

use build::{Build, OnFailure, held};

use oer_build_image_checks::test_support::{
    Requested, final_sizes, inspect_data, inspect_inputs, same_level_handler_placement, select,
    select_data,
};
use oer_tools_os_process::Parent;

const FIXTURE: &str = "#![no_std]
#[unsafe(no_mangle)]
#[unsafe(link_section = \".text.unlikely.actual_section\")]
pub extern \"C\" fn worst_handler() -> u32 { 42 }
#[unsafe(no_mangle)]
pub extern \"C\" fn other_handler() -> u32 { 43 }
";

/// The data a handler reaches: a named constant it reads past its start,
/// a carried static and a zero-filled one it writes.
const DATA_FIXTURE: &str = "#![no_std]
#[unsafe(no_mangle)]
pub static TABLE: [u32; 4] = [1, 2, 3, 4];
#[unsafe(no_mangle)]
pub static mut LAST: [u32; 4] = [7, 7, 7, 7];
static mut COUNTS: [u32; 4] = [0; 4];
#[unsafe(no_mangle)]
pub extern \"C\" fn worst_handler() -> u32 {
    unsafe {
        COUNTS[2] = COUNTS[2].wrapping_add(1);
        LAST[1] = TABLE[1];
        COUNTS[0]
    }
}
";

/// The fixture `source` compiled by the pinned rustc from its standard
/// input into `directory`: the relocatable object's path.
fn compiled(directory: &Path, source: &str) -> PathBuf {
    let object = directory.join("fixture.o");
    let mut child = Command::new(
        oer_tools_repository_toolchain::program(
            Parent::test_owner(),
            oer_tools_repository_toolchain::Tool::Rustc,
        )
        .unwrap(),
    )
    .current_dir(build::root())
    .args([
        "--edition=2024",
        "--crate-type=lib",
        "--crate-name=fixture",
        "--emit=obj",
        "--target",
        "riscv32imac-unknown-none-elf",
        "-C",
        "panic=abort",
        "-",
        "-o",
    ])
    .arg(&object)
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(source.as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    object
}

/// `bytes`, one object, as an `ar` archive of the member `fixture.o`.
fn archive(bytes: &[u8]) -> Vec<u8> {
    let mut archive = b"!<arch>\n".to_vec();
    archive.extend_from_slice(
        format!(
            "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
            "fixture.o/",
            0,
            0,
            0,
            644,
            bytes.len()
        )
        .as_bytes(),
    );
    archive.extend_from_slice(bytes);
    if !bytes.len().is_multiple_of(2) {
        archive.push(b'\n');
    }
    archive
}

/// `input` linked by the pinned lld into `output` with the link's part of
/// `strict`, whose sections follow the anchors the family's insert rows
/// name, in SRAM; the linked bytes.
fn link(input: &str, strict: &oer_build_chip_render::parts::Strict, output: &Path) -> Vec<u8> {
    let (facts, _) = oer_build_chip_facts::tracked::facts("esp32s31").unwrap();
    let rows = oer_build_chip_facts::sections::family().unwrap();
    let part = oer_build_chip_render::parts::link(
        &facts,
        &rows,
        &oer_build_chip_render::parts::LinkData {
            stacks: Vec::new(),
            strict: strict.clone(),
        },
    )
    .unwrap();
    let part = held("link.x", part.as_bytes());
    // The entry includes the part before its own sections, as the runtime's
    // does: the part's selectors are matched first.
    let script = held(
        "entry",
        format!(
            "ENTRY(worst_handler)\nINCLUDE \"{}\"\nMEMORY {{ \
          SRAM (rwx) : ORIGIN = 0x20000000, LENGTH = 0x1000 \
          RUNTIME_PSRAM (rwx) : ORIGIN = 0x50000000, LENGTH = 0x10000 }}\n\
          SECTIONS {{ \
          .isr.text : {{ *(.isr.text) }} > SRAM \
          .isr.end : {{ }} > SRAM \
          .critical.rodata : {{ *(.critical.rodata) }} > SRAM \
          .critical.rodata.end : {{ }} > SRAM \
          .critical.data : {{ *(.critical.data) }} > SRAM \
          .critical.data.end : {{ }} > SRAM \
          .critical.bss (NOLOAD) : {{ *(.critical.bss) }} > SRAM \
          .critical.bss.end (NOLOAD) : {{ }} > SRAM \
          .text : {{ *(.text .text.*) }} > RUNTIME_PSRAM \
          .rodata : {{ *(.rodata .rodata.* .srodata .srodata.*) }} > RUNTIME_PSRAM \
          .data : {{ *(.data .data.* .sdata .sdata.*) }} > RUNTIME_PSRAM \
          .bss (NOLOAD) : {{ *(.bss .bss.* .sbss .sbss.*) }} > RUNTIME_PSRAM }}\n",
            part.1
        )
        .as_bytes(),
    );
    let result = Command::new(oer_tools_repository_toolchain::lld(Parent::test_owner()).unwrap())
        .current_dir(build::root())
        .args(["-T", &script.1])
        .arg(input)
        .arg("-o")
        .arg(output)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    std::fs::read(output).unwrap()
}

/// Only the pinned compiler and its LLD run, each in this test's own directory.
#[test]
fn two_handlers_at_one_level_are_both_linked_into_sram() {
    let build = Build::new("strict-link", OnFailure::Remove);
    let directory = build.case("link");
    let object = compiled(&directory, FIXTURE);
    let archived = held("libfixture.a", &archive(&std::fs::read(&object).unwrap()));
    let output = directory.join("image.elf");
    // Exercise both direct objects and archive-qualified input selectors.
    for input in [object.to_str().unwrap(), archived.1.as_str()] {
        let none = oer_build_chip_render::parts::Strict::default();
        let first_bytes = link(input, &none, &output);
        let first = oer_analysis_elf::Executable::read(&first_bytes).unwrap();
        let handlers = ["worst_handler", "other_handler"].map(|name| {
            let function = first.symbol(name).unwrap();
            assert!(function.address >= 0x50000000);
            oer_build_image_stack::Function {
                address: oer_portable_values_address_space::Address::new(
                    u32::try_from(function.address).unwrap(),
                ),
                size: oer_portable_values_address_space::Offset::of_field("size", function.size)
                    .unwrap(),
                names: vec![name.into()],
                section: oer_analysis_elf::SectionIndex::new(0),
            }
        });
        let code = same_level_handler_placement(handlers.clone());
        let sections = inspect_inputs(
            &oer_tools_os_durable::Host,
            &[OsString::from(input)],
            "rv32imac",
        )
        .unwrap();
        let requests: Vec<_> = code
            .strict_cached()
            .map(|(address, size)| {
                let function = handlers
                    .iter()
                    .find(|function| {
                        function.address
                            == oer_portable_values_address_space::Address::new(address.get())
                    })
                    .unwrap();
                Requested {
                    name: function.names[0].clone(),
                    symbols: function.names.clone(),
                    size,
                }
            })
            .collect();
        let mut plan = select(&requests, &sections, 4096).unwrap();
        let strict = plan.strict();
        assert!(
            strict
                .code
                .iter()
                .any(|selected| selected.section.contains(".text.unlikely.actual_section"))
        );
        let second_bytes = link(input, &strict, &output);
        let second = oer_analysis_elf::Executable::read(&second_bytes).unwrap();
        for handler in &handlers {
            let symbol = second.symbol(&handler.names[0]).unwrap();
            assert!(
                (0x20000000..0x20001000).contains(&symbol.address),
                "{} was not placed in SRAM",
                handler.names[0]
            );
        }
        final_sizes(&mut plan, &second_bytes).unwrap();
        for function in &plan.functions {
            assert_eq!(function.size, second.symbol(&function.symbol).unwrap().size);
        }
    }
}

/// The data a handler reaches moves into SRAM by its input sections: the
/// pinned lld takes the selectors the placement writes, each into the
/// output section of its contents, and the addresses the selection was
/// given lie in SRAM after the second link.
#[test]
fn the_data_a_handler_reaches_is_linked_into_sram() {
    let build = Build::new("strict-data-link", OnFailure::Remove);
    let directory = build.case("link");
    let object = compiled(&directory, DATA_FIXTURE);
    let archived = held("libfixture.a", &archive(&std::fs::read(&object).unwrap()));
    let output = directory.join("image.elf");
    for input in [object.to_str().unwrap(), archived.1.as_str()] {
        let none = oer_build_chip_render::parts::Strict::default();
        let first_bytes = link(input, &none, &output);
        let first = oer_analysis_elf::Executable::read(&first_bytes).unwrap();
        let named = |elf: &oer_analysis_elf::Executable<'_>, part: &str| {
            elf.symbols()
                .find(|symbol| {
                    symbol.name == part || symbol.name.ends_with(&format!("{}{part}", part.len()))
                })
                .unwrap_or_else(|| panic!("no symbol names {part}"))
                .address
        };
        let table = named(&first, "TABLE");
        assert!(table >= 0x50000000);
        // The second word of the table, the carried static and the
        // zero-filled one.
        let reached = [
            (table + 4, "worst_handler"),
            (named(&first, "LAST"), "worst_handler"),
            (named(&first, "COUNTS"), "worst_handler"),
        ];
        let sections = inspect_data(
            &oer_tools_os_durable::Host,
            &[OsString::from(input)],
            "rv32imac",
        )
        .unwrap();
        let plan = select_data(&reached, &first_bytes, &sections).unwrap();
        assert!(plan.unplaced.is_empty(), "{:?}", plan.unplaced);
        assert_eq!(plan.objects.len(), 3, "{:?}", plan.objects);
        let strict = plan.strict();
        let holds =
            |kind: &std::collections::BTreeSet<oer_build_chip_render::parts::Selected>,
             part: &str| kind.iter().any(|selected| selected.section.contains(part));
        assert!(strict.code.is_empty());
        assert!(holds(&strict.constants, "TABLE") && !holds(&strict.constants, "LAST"));
        assert!(holds(&strict.data, "LAST"));
        assert!(holds(&strict.zeroed, "COUNTS"));
        let second_bytes = link(input, &strict, &output);
        let second = oer_analysis_elf::Executable::read(&second_bytes).unwrap();
        for part in ["TABLE", "LAST", "COUNTS"] {
            assert!(
                (0x20000000..0x20001000).contains(&named(&second, part)),
                "{part} was not placed in SRAM: {:#x}",
                named(&second, part)
            );
        }
        // The same addresses of the second link select the same sections:
        // the fixed point.
        let again = [
            (named(&second, "TABLE") + 4, "worst_handler"),
            (named(&second, "LAST"), "worst_handler"),
            (named(&second, "COUNTS"), "worst_handler"),
        ];
        assert_eq!(
            select_data(&again, &second_bytes, &sections)
                .unwrap()
                .objects,
            plan.objects
        );
    }
}
