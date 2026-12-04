#![allow(clippy::unwrap_used, reason = "test code: a test may panic")]
//! The strict placement's fragment laid out by the pinned lld: two
//! handlers of one interrupt level, which the interrupt check places as
//! strict code, both move into SRAM. The pinned rustc compiles the fixture
//! from its standard input into the test's own build directory under
//! `CARGO_TARGET_TMPDIR`; the archive, the link script and the fragments
//! are held in memory (memfds lld reads by their `/proc/<pid>/fd` paths),
//! and lld writes only its output there.

use std::{
    ffi::OsString,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use oer_tools_image_checks::test_support::{
    Requested, final_sizes, inspect_inputs, same_level_handler_placement, select,
};
use oer_tools_os_process::Parent;

const FIXTURE: &str = "#![no_std]
#[unsafe(no_mangle)]
#[unsafe(link_section = \".text.unlikely.actual_section\")]
pub extern \"C\" fn worst_handler() -> u32 { 42 }
#[unsafe(no_mangle)]
pub extern \"C\" fn other_handler() -> u32 { 43 }
";

/// The test's own build directory, empty.
fn build_directory() -> PathBuf {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join("strict-link");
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

/// The fixture compiled by the pinned rustc from its standard input into
/// `directory`: the relocatable object's path.
fn compiled(directory: &Path) -> PathBuf {
    let object = directory.join("fixture.o");
    let mut child = Command::new(
        oer_tools_repository_toolchain::program(
            Parent::test_owner(),
            oer_tools_repository_toolchain::Tool::Rustc,
        )
        .unwrap(),
    )
    .current_dir(directory)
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
        .write_all(FIXTURE.as_bytes())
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
    let fragment = held("strict-text", fragment.as_bytes());
    let script = held(
        "link",
        format!(
            "ENTRY(worst_handler)\nSECTIONS {{ .isr.text 0x20000000 : {{ INCLUDE \"{}\" }} .text 0x50000000 : {{ *(.text .text.*) }} }}\n",
            fragment.1
        )
        .as_bytes(),
    );
    let result = Command::new(oer_tools_repository_toolchain::lld(Parent::test_owner()).unwrap())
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
    let directory = build_directory();
    let object = compiled(&directory);
    let archived = held("libfixture.a", &archive(&std::fs::read(&object).unwrap()));
    let output = directory.join("image.elf");
    // Exercise both direct objects and archive-qualified input selectors.
    for input in [object.to_str().unwrap(), archived.1.as_str()] {
        let first_bytes = link(input, "", &output);
        let first = oer_tools_analysis_elf::Elf::parse(&first_bytes).unwrap();
        let handlers = ["worst_handler", "other_handler"].map(|name| {
            let function = first.symbol(name).unwrap();
            assert!(function.address >= 0x50000000);
            oer_tools_image_stack::Function {
                address: u32::try_from(function.address).unwrap(),
                size: u32::try_from(function.size).unwrap(),
                names: vec![name.into()],
                section: 0,
            }
        });
        let code = same_level_handler_placement(handlers.clone());
        let sections =
            inspect_inputs(&oer_tools_os_durable::Host, &[OsString::from(input)]).unwrap();
        let requests: Vec<_> = code
            .strict_cached()
            .map(|(address, size)| {
                let function = handlers
                    .iter()
                    .find(|function| function.address == address)
                    .unwrap();
                Requested {
                    name: function.names[0].clone(),
                    symbols: function.names.clone(),
                    size: u64::from(size),
                }
            })
            .collect();
        let mut plan = select(&requests, &sections, 4096).unwrap();
        assert!(plan.fragment().contains(".text.unlikely.actual_section"));
        let second_bytes = link(input, &plan.fragment(), &output);
        let second = oer_tools_analysis_elf::Elf::parse(&second_bytes).unwrap();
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
