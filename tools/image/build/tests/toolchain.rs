//! What the pinned toolchain's programs do with what the pipeline gives
//! them: rustc with the flags of an image build, ld.lld with the shared
//! bootstrap script. Each test runs its program into a build directory of
//! its own below `CARGO_TARGET_TMPDIR`, the one exception of the
//! repository's test rule for a program of the pinned toolchain.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::disallowed_methods,
    clippy::disallowed_macros,
    reason = "test code: a test may panic"
)]

use std::{
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

use oer_tools_image_build::{compiler::rustflags, instrumentation::Instrumentation};
use oer_tools_os_process::Parent;
use oer_tools_repository_toolchain::Tool;

/// The build directory of the test `name`, empty: its own, below the
/// directory Cargo gives this package's integration tests.
fn build_directory(name: &str) -> PathBuf {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("toolchain")
        .join(name);
    if let Err(error) = std::fs::remove_dir_all(&directory) {
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
    }
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

/// The pinned rustc compiling `source`, given on its standard input, as the
/// library `name` with `arguments`.
fn rustc(name: &str, source: &str, arguments: &[String]) -> Output {
    let rustc = oer_tools_repository_toolchain::program(Parent::test_owner(), Tool::Rustc).unwrap();
    let mut child = Command::new(rustc)
        .env("RUSTC_BOOTSTRAP", "1")
        .args(["--edition=2024", "--crate-type=lib", "--emit=obj"])
        .args(["--crate-name", name])
        .args(arguments)
        .arg("-")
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
    child.wait_with_output().unwrap()
}

#[test]
fn image_moves_above_the_policy_limit_warn_and_compile() {
    let directory = build_directory("move-limit");
    for limit in [64, 4096] {
        let mut flags = rustflags(
            vec!["-A".into(), "large-assignments".into()],
            limit,
            Path::new("/unused-image-linker"),
            &Instrumentation::default(),
        )
        .unwrap();
        // Object emission runs code generation's move lint without invoking
        // the image linker or depending on a chip's inputs.
        flags.extend(["-C".into(), "opt-level=3".into(), "--out-dir".into()]);
        flags.push(directory.display().to_string());
        for bytes in [limit, limit + 1] {
            let output = rustc(
                "move_limit",
                &format!(
                    "#![no_std]\n\
                     #[unsafe(no_mangle)]\n\
                     pub fn move_value(value: &[u8; {bytes}]) -> u8 {{\n\
                         let copied = core::hint::black_box(*value);\n\
                         copied[core::hint::black_box(1)]\n\
                     }}\n"
                ),
                &flags,
            );
            let diagnostics = String::from_utf8_lossy(&output.stderr);
            assert!(
                output.status.success(),
                "{bytes}-byte move with limit {limit}: {diagnostics}"
            );
            if bytes > limit {
                assert!(
                    diagnostics.contains(&format!("warning: moving {bytes} bytes")),
                    "{diagnostics}"
                );
                assert!(
                    diagnostics.contains(&format!("current maximum size is {limit}")),
                    "{diagnostics}"
                );
            } else {
                assert!(!diagnostics.contains("warning: moving"), "{diagnostics}");
            }
        }
    }
}

#[test]
fn pinned_codegen_keeps_different_callback_origins_in_distinct_functions() {
    let directory = build_directory("callback-origins");
    let source = r#"
        #![no_std]
        pub trait A { fn m(&self) -> u32; }
        pub trait B { fn n(&self) -> u32; }
        #[inline(never)] pub fn call_a(x: &dyn A) -> u32 { x.m().wrapping_add(5) }
        #[inline(never)] pub fn call_b(x: &dyn B) -> u32 { x.n().wrapping_add(5) }
    "#;
    for merge_disabled in [false, true] {
        let mut flags = rustflags(
            Vec::new(),
            4096,
            Path::new("/unused-linker"),
            &Instrumentation::default(),
        )
        .unwrap();
        if !merge_disabled {
            flags.retain(|flag| flag != "-Zmerge-functions=disabled");
        }
        let object = directory.join(format!("origins-{merge_disabled}.o"));
        flags.extend(
            [
                "--target",
                "riscv32imafc-unknown-none-elf",
                "-Copt-level=3",
                "-Cdebuginfo=2",
                "-o",
            ]
            .map(str::to_owned),
        );
        flags.push(object.display().to_string());
        let output = rustc("origins", source, &flags);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let bytes = std::fs::read(object).unwrap();
        let elf = oer_tools_analysis_elf::Elf::parse(&bytes).unwrap();
        let origins = elf
            .symbols()
            .filter(|symbol| {
                symbol.defined
                    && (symbol.demangled().ends_with("::call_a")
                        || symbol.demangled().ends_with("::call_b"))
            })
            .map(|symbol| (symbol.section, symbol.address))
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            origins.len(),
            if merge_disabled { 2 } else { 1 },
            "MergeFunctions disabled: {merge_disabled}"
        );
    }
}

/// The relocatable object of the bootstrap loader fixture: an entry, the
/// ESP-IDF application descriptor and read-only payload and tuning
/// reference inputs of `profile`'s sizes. The committed
/// `src/staged/fixtures/bootstrap-loader.o` is this object for the
/// esp32s31 profile, and `bootstrap-loader.elf` its link by
/// [`loader_fixture`] (`src/staged/fixtures/README.md`).
fn loader_object(profile: &oer_tools_chip_profile::Profile) -> Vec<u8> {
    use object::write::{Object, Symbol, SymbolSection};
    use object::{
        Architecture, BinaryFormat, Endianness, SectionKind, SymbolFlags, SymbolKind, SymbolScope,
    };
    let mut object = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let code = object.add_section(vec![], b".text.entry".to_vec(), SectionKind::Text);
    object.append_section_data(code, &0x00008067_u32.to_le_bytes(), 4);
    object.add_symbol(Symbol {
        name: b"_start".to_vec(),
        value: 0,
        size: 4,
        kind: SymbolKind::Text,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(code),
        flags: SymbolFlags::None,
    });
    let mut descriptor = vec![0; 256];
    descriptor[..4].copy_from_slice(&0xabcd5432_u32.to_le_bytes());
    descriptor[180] = 16;
    let staged = profile.facts.staged.as_ref().unwrap();
    for (name, bytes) in [
        (".flash.appdesc", descriptor),
        (".psram.runtime.payload", vec![0x31; 64]),
        (
            ".flash.tuning.reference",
            vec![0x53; staged.flash_tuning_reference_bytes as usize],
        ),
    ] {
        let section =
            object.add_section(vec![], name.as_bytes().to_vec(), SectionKind::ReadOnlyData);
        object.append_section_data(section, &bytes, 4);
    }
    object.write().unwrap()
}

/// The committed fixtures of the staged encoder's test
/// (`src/staged/fixtures/README.md`): the loader object, its script and
/// their link through the shared script.
const FIXTURE_OBJECT: &[u8] = include_bytes!("../src/staged/fixtures/bootstrap-loader.o");
const FIXTURE_SCRIPT: &str = include_str!("../src/staged/fixtures/bootstrap-loader.x");
const FIXTURE_ELF: &[u8] = include_bytes!("../src/staged/fixtures/bootstrap-loader.elf");

/// `bytes` in a memfd of this process, and the path a child opens it by:
/// `/proc/<this process>/fd/<n>`. The descriptor closes on exec, so no
/// child inherits it; it lives while the returned file does.
fn held(name: &str, bytes: &[u8]) -> (std::fs::File, PathBuf) {
    use std::os::fd::AsRawFd as _;
    let mut memory = std::fs::File::from(
        rustix::fs::memfd_create(name, rustix::fs::MemfdFlags::CLOEXEC).unwrap(),
    );
    memory.write_all(bytes).unwrap();
    let path = PathBuf::from(format!(
        "/proc/{}/fd/{}",
        std::process::id(),
        memory.as_raw_fd()
    ));
    (memory, path)
}

/// Link the loader object through the shared script (`split`), or an old
/// contiguous-data layout, into `directory`. The real espflash encoder then
/// decides how many mapped ESP records the loader sees; ELF section count is
/// not it. lld reads its object and script from memfds of this process and
/// writes only its output. Through the shared script, the object and the
/// script are the committed fixtures, and the link is the committed ELF.
fn loader_fixture(
    directory: &Path,
    profile: &oer_tools_chip_profile::Profile,
    split: bool,
) -> Vec<u8> {
    let object = loader_object(profile);
    let memory = profile.facts.memory.as_ref().unwrap();
    let staged = profile.facts.staged.as_ref().unwrap();
    let chain = profile.facts.boot_chain.as_ref().unwrap();
    let body = if split {
        "INCLUDE bootstrap/sections.x"
    } else {
        "SECTIONS { .rwtext : { *(.text*) } > SRAM
 .flash.appdesc : { *(.flash.appdesc) } > RODATA
 .flash.rodata : { *(.psram.runtime.payload) *(.flash.tuning.reference) } > RODATA }"
    };
    let script = format!(
        "OUTPUT_ARCH(riscv)\nENTRY(_start)\nMEMORY {{ SRAM (rwx) : ORIGIN = {}, LENGTH = {}\n RODATA (r) : ORIGIN = {}, LENGTH = {}\n PSRAM (rw) : ORIGIN = {}, LENGTH = {}\n RETAINED (rw) : ORIGIN = {}, LENGTH = {} }}\n{body}\n",
        memory.sram.origin(),
        memory.sram.length(),
        memory.flash_xip.origin() + staged.image_segment_header_bytes,
        memory.flash_xip.length() - staged.image_segment_header_bytes,
        memory.psram.unwrap().origin(),
        memory.psram.unwrap().length(),
        memory.retained.unwrap().origin(),
        memory.retained.unwrap().length(),
    );
    if split {
        assert!(
            object == FIXTURE_OBJECT,
            "bootstrap-loader.o is not loader_object's: regenerate it (fixtures/README.md)"
        );
        assert_eq!(script, FIXTURE_SCRIPT, "bootstrap-loader.x");
    }
    let (_object, object_path) = held("loader-object", &object);
    let (_script, script_path) = held("loader-script", script.as_bytes());
    let output = directory.join("loader.elf");
    // The shared script is the subject: the checkout's own.
    let scripts =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../chips/family/platform/layout/linker");
    let result = Command::new(oer_tools_repository_toolchain::lld(Parent::test_owner()).unwrap())
        .arg("-L")
        .arg(scripts)
        .arg("-T")
        .arg(script_path)
        .arg(format!("--defsym=MMU_PAGE_BYTES={}", staged.mmu_page_bytes))
        .arg(format!(
            "--defsym=IMAGE_SEGMENT_HEADER_BYTES={}",
            staged.image_segment_header_bytes
        ))
        .arg(format!(
            "--defsym=FLASH_TUNING_REFERENCE_BYTES={}",
            staged.flash_tuning_reference_bytes
        ))
        .arg(format!(
            "--defsym=RETAINED_ORIGIN={}",
            memory.retained.unwrap().origin()
        ))
        .arg(format!(
            "--defsym=SECOND_STAGE_LOADER_START={}",
            chain.second_stage_loader_start
        ))
        .arg(object_path)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    oer_tools_image_checks::placement::bootstrap(memory.sram, memory.flash_xip, &output).unwrap();
    let linked = std::fs::read(output).unwrap();
    if split {
        assert!(
            linked == FIXTURE_ELF,
            "bootstrap-loader.elf is not the shared script's link: regenerate it (fixtures/README.md)"
        );
    }
    linked
}

/// The README's command for `bootstrap-loader.o`: [`loader_object`] of the
/// esp32s31 profile, printed in upper-case hex (what coreutils' `basenc
/// --base16` decodes) on one line after `loader-object `.
#[test]
#[ignore = "prints the fixture object for src/staged/fixtures/README.md"]
fn print_the_loader_object() {
    let profile = oer_tools_chip_profile::Profile::tracked("esp32s31").unwrap();
    let hex = loader_object(&profile)
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<String>();
    println!("\nloader-object {hex}");
}

/// Hand `profile`'s partition table `text` to espflash, which reads it
/// from a path alone: a memfd of this process holding it, which the flash
/// map then names as `/proc/self/fd/<n>`, and `fs` at that path for the
/// pipeline's own reads. The memfd lives while the returned file does.
fn held_partition_table(
    fs: &oer_tools_os_durable::Memory,
    profile: &mut oer_tools_chip_profile::Profile,
    text: &str,
) -> std::fs::File {
    use std::os::fd::AsRawFd as _;
    let mut memory = std::fs::File::from(
        rustix::fs::memfd_create("partition-table", rustix::fs::MemfdFlags::CLOEXEC).unwrap(),
    );
    memory.write_all(text.as_bytes()).unwrap();
    let flash = profile.facts.flash.as_mut().unwrap();
    flash.partitions = format!("/proc/self/fd/{}", memory.as_raw_fd());
    fs.put(Path::new(&flash.partitions), text.as_bytes())
        .unwrap();
    memory
}

#[test]
fn the_shared_script_encodes_two_read_only_mappings_and_the_loader_rejects_one() {
    let mut profile = oer_tools_chip_profile::Profile::tracked("esp32s31").unwrap();
    // espflash reads the partition table from a path alone: the chip's
    // table from the source in a memfd of this process, which the flash
    // map names as `/proc/self/fd/<n>` (absolute, so the root joined to it
    // leaves it), open until the encode returns.
    let fs = oer_tools_os_durable::Memory::new();
    let _table = held_partition_table(
        &fs,
        &mut profile,
        include_str!("../../../../chips/esp32s31/facts/partitions/applications.csv"),
    );
    let flash = profile.facts.flash.clone().unwrap();
    for split in [false, true] {
        let directory = build_directory(&format!("loader-mappings-{split}"));
        let bytes = loader_fixture(&directory, &profile, split);
        let bundle = oer_tools_image_bundle::ImageBundle::new(
            &directory,
            &profile,
            flash.clone(),
            oer_tools_image_bundle::Build::Package(oer_tools_image_bundle::BuildChoice {
                features: Vec::new(),
                default_features: true,
                instrumentation: Vec::new(),
            }),
        );
        let result = oer_tools_image_build::staged::encode_application(
            &fs,
            Path::new("/repository"),
            &profile,
            &bytes,
            &bundle,
        );
        if split {
            let (_, report) = result.unwrap();
            assert!(report.unwrap().contains("mapped-segments=2 expected=2"));
        } else {
            let error = result.unwrap_err().to_string();
            assert!(
                error.contains("requires 2 mapped ESP segments, found 1"),
                "{error}"
            );
        }
    }
}
