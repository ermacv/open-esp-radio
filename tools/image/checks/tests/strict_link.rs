#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a test may panic"
)]
//! The strict placement's fragment laid out by the pinned lld: two
//! handlers of one interrupt level, which the interrupt check places as
//! strict code, both move into SRAM. The pinned rustc compiles the fixture
//! from its standard input into a build directory of this process under
//! `CARGO_TARGET_TMPDIR`; lld links that output, and the test reads it to
//! select the sections. The archive, the link script and the fragments are
//! held in memory (memfds lld reads by their `/proc/<pid>/fd` paths), and
//! lld writes only its output there.

use std::{
    ffi::OsString,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

mod build;

use build::{Build, OnFailure, held};

use oer_tools_image_checks::test_support::{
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

/// `input` linked by the pinned lld into `output` with `fragment` as the
/// SRAM section's selectors; the linked bytes.
fn link(input: &str, fragment: &str, output: &Path) -> Vec<u8> {
    link_with(
        input,
        &[
            fragment.to_owned(),
            String::new(),
            String::new(),
            String::new(),
        ],
        output,
    )
}

/// `input` linked by the pinned lld into `output` with `fragments`, the
/// placement's, as the selectors of the SRAM sections of code, read-only
/// data, carried data and zero-filled data; the linked bytes.
fn link_with(input: &str, fragments: &[String; 4], output: &Path) -> Vec<u8> {
    let [text, rodata, data, bss] = fragments;
    let text = held("strict-text", text.as_bytes());
    let rodata = held("strict-rodata", rodata.as_bytes());
    let data = held("strict-data", data.as_bytes());
    let bss = held("strict-bss", bss.as_bytes());
    let script = held(
        "link",
        format!(
            "ENTRY(worst_handler)\nSECTIONS {{ \
             .isr.text 0x20000000 : {{ INCLUDE \"{}\" }} \
             .critical.rodata 0x20000400 : {{ INCLUDE \"{}\" }} \
             .critical.data 0x20000800 : {{ INCLUDE \"{}\" }} \
             .critical.bss 0x20000c00 (NOLOAD) : {{ INCLUDE \"{}\" }} \
             .text 0x50000000 : {{ *(.text .text.*) }} \
             .rodata : {{ *(.rodata .rodata.* .srodata .srodata.*) }} \
             .data : {{ *(.data .data.* .sdata .sdata.*) }} \
             .bss (NOLOAD) : {{ *(.bss .bss.* .sbss .sbss.*) }} }}\n",
            text.1, rodata.1, data.1, bss.1
        )
        .as_bytes(),
    );
    let result = Command::new(oer_tools_repository_toolchain::lld(Parent::test_owner()).unwrap())
        .current_dir(build::root())
        .arg("-T")
        .arg(&script.1)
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
        let first_bytes = link(input, "", &output);
        let first = oer_tools_analysis_elf::Executable::read(&first_bytes).unwrap();
        let handlers = ["worst_handler", "other_handler"].map(|name| {
            let function = first.symbol(name).unwrap();
            assert!(function.address >= 0x50000000);
            oer_tools_image_stack::Function {
                address: oer_tools_analysis_riscv_decode::Address::new(
                    u32::try_from(function.address).unwrap(),
                ),
                size: oer_tools_analysis_riscv_decode::Offset::of_field("size", function.size)
                    .unwrap(),
                names: vec![name.into()],
                section: oer_tools_analysis_elf::SectionIndex::new(0),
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
                            == oer_tools_analysis_riscv_decode::Address::new(address.get())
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
        assert!(plan.fragment().contains(".text.unlikely.actual_section"));
        let second_bytes = link(input, &plan.fragment(), &output);
        let second = oer_tools_analysis_elf::Executable::read(&second_bytes).unwrap();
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
        let first_bytes = link(input, "", &output);
        let first = oer_tools_analysis_elf::Executable::read(&first_bytes).unwrap();
        let named = |elf: &oer_tools_analysis_elf::Executable<'_>, part: &str| {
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
        let fragments = plan.fragments();
        assert!(fragments[0].is_empty());
        assert!(fragments[1].contains("TABLE") && !fragments[1].contains("LAST"));
        assert!(fragments[2].contains("LAST"));
        assert!(fragments[3].contains("COUNTS"));
        let second_bytes = link_with(input, &fragments, &output);
        let second = oer_tools_analysis_elf::Executable::read(&second_bytes).unwrap();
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
