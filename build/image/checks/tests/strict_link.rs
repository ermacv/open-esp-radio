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

#[expect(dead_code, reason = "this test uses the parts it needs")]
mod build;

use build::{Build, OnFailure, held};

use oer_build_image_checks::test_support::{
    Requested, UncachedFixture, final_sizes, inspect_data, inspect_inputs,
    same_level_handler_placement, select, select_data,
};
use oer_host_os_process::Parent;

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

/// A function marked to run without the cache, by the section of its mark. It calls a function
/// whose `match` the compiler makes a table of, and by a pointer another, which is not its reach.
const UNCACHED_FIXTURE: &str = "#![no_std]
#[unsafe(no_mangle)]
#[inline(never)]
#[unsafe(link_section = \".uncached.text.fixture::walk\")]
pub extern \"C\" fn walk(at: u32, wake: extern \"C\" fn()) -> u32 { tell(wake); step(at) ^ 1 }
#[unsafe(no_mangle)]
#[inline(never)]
pub extern \"C\" fn tell(wake: extern \"C\" fn()) { wake(); wake() }
#[unsafe(no_mangle)]
#[inline(never)]
pub extern \"C\" fn step(at: u32) -> u32 {
    match at { 0 => 7, 1 => 19, 2 => 4, 3 => 1000, 4 => 77, 5 => 3, 6 => 90, 7 => 41, _ => 0 }
}
#[unsafe(no_mangle)]
pub extern \"C\" fn wakes() {}
#[unsafe(no_mangle)]
pub extern \"C\" fn worst_handler() -> u32 { walk(3, wakes) }
";

/// The fixture `source` compiled by the pinned rustc from its standard
/// input into `directory`: the relocatable object's path.
fn compiled(directory: &Path, source: &str) -> PathBuf {
    let object = directory.join("fixture.o");
    let mut child = Command::new(
        oer_build_repository_toolchain::program(
            Parent::test_owner(),
            oer_build_repository_toolchain::Tool::Rustc,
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
    let rows = oer_build_chip_facts::sections::family().unwrap();
    let part = oer_build_chip_render::parts::link(
        &rows,
        &oer_build_chip_render::parts::LinkData {
            purpose: oer_build_chip_render::parts::Purpose::Image,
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
          .uncached.text : {{ *(.uncached.text.*) }} > SRAM \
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
    let result = Command::new(oer_build_repository_toolchain::lld(Parent::test_owner()).unwrap())
        .current_dir(build::root())
        .args(["-T", &script.1, "--emit-relocs"])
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
            &oer_host_os_files::Host,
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
            &oer_host_os_files::Host,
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

/// What a marked function reaches goes with it: the function it calls and the table of that
/// function's `match`, and not what it enters by a pointer. Where it cannot go, the link is refused
/// with the path.
#[test]
fn what_a_marked_function_reaches_is_linked_into_sram() {
    let build = Build::new("uncached-link", OnFailure::Remove);
    let directory = build.case("link");
    let object = compiled(&directory, UNCACHED_FIXTURE);
    let input = object.to_str().unwrap();
    let output = directory.join("image.elf");
    let first = link(
        input,
        &oer_build_chip_render::parts::Strict::default(),
        &output,
    );
    let arguments = [OsString::from(input)];
    let code = inspect_inputs(&oer_host_os_files::Host, &arguments, "rv32imac").unwrap();
    let data = inspect_data(&oer_host_os_files::Host, &arguments, "rv32imac").unwrap();
    let fixture = UncachedFixture::of(first, "esp32s31").unwrap();
    assert!(
        fixture
            .check()
            .unwrap_err()
            .to_string()
            .contains("walk -> step")
    );
    // A page short by one octet, and a function that no input section holds.
    let needed: u64 = {
        let whole = fixture.place(&code, &data, 4096).unwrap();
        whole.functions.iter().map(|f| f.section_bytes).sum()
    };
    let short = fixture.place(&code, &data, needed - 1).unwrap_err();
    assert!(short.to_string().contains("short by 1 bytes"), "{short}");
    let unheld = fixture.place(&[], &data, 4096).unwrap_err();
    assert!(
        unheld.to_string().contains("reached by walk -> step"),
        "{unheld}"
    );
    let unnamed = fixture.place(&code, &[], 4096).unwrap_err();
    assert!(
        unnamed.to_string().contains("reached by walk -> step"),
        "{unnamed}"
    );

    let placement = fixture.place(&code, &data, 4096).unwrap();
    let names: Vec<_> = placement.functions.iter().map(|f| &f.name).collect();
    assert_eq!(names, ["step", "tell"]);
    assert_eq!(placement.objects.len(), 1, "{:?}", placement.objects);
    let second = link(input, &placement.strict(), &output);
    let placed = UncachedFixture::of(second, "esp32s31").unwrap();
    placed.check().unwrap();
    let report = placed.report(&placement).unwrap();
    let [root] = report.as_slice() else {
        panic!("one root: {report:?}")
    };
    assert_eq!(root.function, "walk");
    let reached: std::collections::BTreeSet<_> =
        root.code.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(reached, ["step", "tell", "walk"].into());
    assert_eq!(root.tables.len(), 1);
    assert_eq!(root.indirect, ["tell"]);
}

/// Data that the program writes are not moved behind their owner's back: the refusal names them
/// and the path.
#[test]
fn data_that_a_marked_function_writes_is_refused_by_its_name_and_path() {
    const WRITES: &str = "#![no_std]
#[unsafe(no_mangle)]
pub static mut COUNTS: [u32; 4] = [0; 4];
#[unsafe(no_mangle)]
#[inline(never)]
#[unsafe(link_section = \".uncached.text.fixture::walk\")]
pub extern \"C\" fn walk() { count() }
#[unsafe(no_mangle)]
#[inline(never)]
pub extern \"C\" fn count() { unsafe { COUNTS[2] = COUNTS[2].wrapping_add(1) } }
#[unsafe(no_mangle)]
pub extern \"C\" fn worst_handler() { walk() }
";
    let build = Build::new("uncached-writes", OnFailure::Remove);
    let directory = build.case("link");
    let object = compiled(&directory, WRITES);
    let input = object.to_str().unwrap();
    let first = link(
        input,
        &oer_build_chip_render::parts::Strict::default(),
        &directory.join("image.elf"),
    );
    let arguments = [OsString::from(input)];
    let code = inspect_inputs(&oer_host_os_files::Host, &arguments, "rv32imac").unwrap();
    let data = inspect_data(&oer_host_os_files::Host, &arguments, "rv32imac").unwrap();
    let refused = UncachedFixture::of(first, "esp32s31")
        .unwrap()
        .place(&code, &data, 4096)
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("`COUNTS`") && refused.contains("reached by walk -> count"),
        "{refused}"
    );
}
