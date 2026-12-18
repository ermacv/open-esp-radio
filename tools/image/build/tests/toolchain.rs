//! What the pinned toolchain's programs do with what the pipeline gives
//! them: rustc with the flags of an image build, ld.lld with the shared
//! bootstrap script. Each test runs its program into a build of this
//! process below `CARGO_TARGET_TMPDIR` (`<name>-<pid>`), the one exception
//! of the repository's test rule for a program of the pinned toolchain.
//! Every program starts at the checkout's root, so `rust-toolchain.toml`
//! pins rustc as it pins Cargo; lld's path comes from the sysroot the
//! pinned rustc prints at the checkout's root.
//! Its inputs stay in this process's memory:
//! rustc reads its source on its standard input, lld its object and its
//! scripts, the product's `bootstrap/sections.x` and `flash-sections.x`
//! by `include_str!` among them, from memfds.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::disallowed_methods,
    clippy::disallowed_macros,
    clippy::panic,
    reason = "test code: a test may panic"
)]

use std::{
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

use oer_tools_image_build::{
    compiler::rustflags, instrumentation::Instrumentation, target_features::TargetFeatures,
};
use oer_tools_os_process::Parent;
use oer_tools_repository_toolchain::Tool;

/// The checkout's root, where every program starts.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// What a build's drop does with its directory when its test fails.
#[derive(Clone, Copy)]
enum OnFailure {
    /// The directory goes, as when the test passes.
    Remove,
    /// The directory stays, so that its output can be copied over a
    /// committed fixture; the next process of this number empties it.
    Keep,
}

/// This process's own build directory `<name>-<pid>` below the one Cargo
/// gives this package's integration tests, which its drop removes.
struct Build {
    directory: PathBuf,
    on_failure: OnFailure,
}

impl Build {
    /// The build `name`, emptied first: a directory of this name is left by
    /// an ended process whose process number this one has now.
    fn new(name: &str, on_failure: OnFailure) -> Self {
        let directory =
            Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
        if let Err(error) = std::fs::remove_dir_all(&directory) {
            assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
        }
        Self {
            directory,
            on_failure,
        }
    }

    /// The directory of the case `name`, made.
    fn case(&self, name: &str) -> PathBuf {
        let directory = self.directory.join(name);
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }
}

impl Drop for Build {
    fn drop(&mut self) {
        let panicking = std::thread::panicking();
        if panicking && matches!(self.on_failure, OnFailure::Keep) {
            return;
        }
        if let Err(error) = std::fs::remove_dir_all(&self.directory)
            && error.kind() != std::io::ErrorKind::NotFound
            && !panicking
        {
            panic!("remove {}: {error}", self.directory.display());
        }
    }
}

/// The pinned rustc compiling `source`, given on its standard input, as the
/// library `name` with `arguments`.
fn rustc(name: &str, source: &str, arguments: &[String]) -> Output {
    let rustc = oer_tools_repository_toolchain::program(Parent::test_owner(), Tool::Rustc).unwrap();
    let mut child = Command::new(rustc)
        .current_dir(root())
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
    let build = Build::new("toolchain-move-limit", OnFailure::Remove);
    let directory = build.case("out");
    for limit in [64, 4096] {
        let mut flags = rustflags(
            vec!["-A".into(), "large-assignments".into()],
            limit,
            Path::new("/unused-image-linker"),
            &Instrumentation::default(),
            TargetFeatures::NONE,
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

/// Two instances whose indirect calls have different classes (`A::m`,
/// `B::n`) and identical code keep a body each: the compiler's classes read
/// a site by the instance whose body holds it.
#[test]
fn pinned_codegen_keeps_two_instances_of_different_classes_in_distinct_bodies() {
    let build = Build::new("toolchain-callback-origins", OnFailure::Remove);
    let directory = build.case("out");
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
            TargetFeatures::NONE,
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
        let object = oer_tools_analysis_elf::Object::read(&bytes).unwrap();
        let origins = object
            .contents()
            .symbols()
            .filter(|symbol| {
                symbol.defined()
                    && (symbol.demangled().ends_with("::call_a")
                        || symbol.demangled().ends_with("::call_b"))
            })
            .map(|symbol| symbol.place)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            origins.len(),
            if merge_disabled { 2 } else { 1 },
            "MergeFunctions disabled: {merge_disabled}"
        );
    }
}

#[test]
fn under_the_image_flags_every_call_is_marked_for_the_linker_s_relaxation() {
    let build = Build::new("toolchain-relaxation", OnFailure::Remove);
    let object = build.case("out").join("relax.o");
    let source = r#"
        #![no_std]
        #[inline(never)] #[unsafe(no_mangle)]
        pub extern "C" fn callee(x: u32) -> u32 { x.wrapping_mul(3) }
        #[unsafe(no_mangle)]
        pub extern "C" fn caller(x: u32) -> u32 { callee(x).wrapping_add(callee(x ^ 1)) }
    "#;
    let mut flags = rustflags(
        Vec::new(),
        4096,
        Path::new("/unused-linker"),
        &Instrumentation::default(),
        TargetFeatures::of(
            "rv32imafc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp_zcmt",
            "riscv32imafc-unknown-none-elf",
        )
        .unwrap(),
    )
    .unwrap();
    flags.extend(
        [
            "--target",
            "riscv32imafc-unknown-none-elf",
            "-Copt-level=3",
            "-o",
        ]
        .map(str::to_owned),
    );
    flags.push(object.display().to_string());
    let output = rustc("relaxation", source, &flags);
    let diagnostics = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{diagnostics}");
    assert!(
        diagnostics.contains("unstable feature specified for `-Ctarget-feature`: `relax`"),
        "{diagnostics}"
    );
    use oer_tools_analysis_riscv_program::rv32;
    let bytes = std::fs::read(object).unwrap();
    let object = oer_tools_analysis_elf::Object::read(&bytes).unwrap();
    let elf = object.contents();
    let mut calls = Vec::new();
    let mut relaxed = std::collections::BTreeSet::new();
    for section in elf.sections().filter(|section| section.executable) {
        for relocation in elf.relocations(section.index).unwrap() {
            let site = (section.index, relocation.offset);
            match relocation.r_type {
                r_type if r_type == rv32::R_RISCV_CALL_PLT.0 => calls.push(site),
                r_type if r_type == rv32::R_RISCV_RELAX.0 => {
                    relaxed.insert(site);
                }
                _ => {}
            }
        }
    }
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(
        calls.iter().all(|call| relaxed.contains(call)),
        "{calls:?} {relaxed:?}"
    );
}

/// The relocatable object of the bootstrap loader fixture: an entry, the
/// ESP-IDF application descriptor and read-only payload and tuning
/// reference inputs of `profile`'s sizes. The committed
/// `src/staged/fixtures/bootstrap-loader.elf` is its link by
/// [`loader_fixture`] for the esp32s31 profile
/// (`src/staged/fixtures/README.md`).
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
            ".flash_tuning.reference",
            vec![0x53; staged.flash_tuning_reference_bytes as usize],
        ),
    ] {
        let section =
            object.add_section(vec![], name.as_bytes().to_vec(), SectionKind::ReadOnlyData);
        object.append_section_data(section, &bytes, 4);
    }
    object.write().unwrap()
}

/// The committed fixture of the staged encoder's test
/// (`src/staged/fixtures/README.md`): the loader object's link through the
/// shared script for the esp32s31 profile.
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
/// not it. The object and the script are memfds of this process, and
/// `directory` holds lld's output alone (`loader.elf`). Through the shared
/// script, the link is the committed ELF; on a mismatch the output stays
/// to replace it (`src/staged/fixtures/README.md`).
fn loader_fixture(
    directory: &Path,
    profile: &oer_tools_chip_profile::Profile,
    split: bool,
) -> Vec<u8> {
    let object = loader_object(profile);
    let memory = profile.facts.memory.as_ref().unwrap();
    let staged = profile.facts.staged.as_ref().unwrap();
    let chain = profile.facts.boot_chain.as_ref().unwrap();
    // The shared script is the subject: the product's own, compiled in,
    // its fragment held beside it.
    let (flash, flash_path) = held(
        "flash-sections",
        include_str!("../../../../chips/family/platform/layout/linker/bootstrap/flash-sections.x")
            .as_bytes(),
    );
    let include = "INCLUDE \"bootstrap/flash-sections.x\"\n";
    let sections =
        include_str!("../../../../chips/family/platform/layout/linker/bootstrap/sections.x");
    assert_eq!(sections.matches(include).count(), 1);
    let (shared, shared_path) = held(
        "sections",
        sections
            .replace(include, &format!("INCLUDE \"{}\"\n", flash_path.display()))
            .as_bytes(),
    );
    let body = if split {
        format!("INCLUDE \"{}\"", shared_path.display())
    } else {
        "SECTIONS { .text : { *(.text*) } > SRAM
 .flash.appdesc : { *(.flash.appdesc) } > FLASH_XIP
 .payload.rodata : { *(.psram.runtime.payload) *(.flash_tuning.reference) } > FLASH_XIP }"
            .to_owned()
    };
    let script = format!(
        "OUTPUT_ARCH(riscv)\nENTRY(_start)\nMEMORY {{ SRAM (rwx) : ORIGIN = {}, LENGTH = {}\n FLASH_XIP (r) : ORIGIN = {}, LENGTH = {}\n PSRAM (rw) : ORIGIN = {}, LENGTH = {}\n RETAINED (rw) : ORIGIN = {}, LENGTH = {} }}\n{body}\n",
        memory.sram.origin(),
        memory.sram.length(),
        memory.flash_xip.origin() + staged.image_segment_header_bytes,
        memory.flash_xip.length() - staged.image_segment_header_bytes,
        memory.psram.unwrap().origin(),
        memory.psram.unwrap().length(),
        memory.retained.unwrap().origin(),
        memory.retained.unwrap().length(),
    );
    let (_object, object_path) = held("loader-object", &object);
    let (_script, script_path) = held("loader-script", script.as_bytes());
    let output = directory.join("loader.elf");
    let result = Command::new(oer_tools_repository_toolchain::lld(Parent::test_owner()).unwrap())
        .current_dir(root())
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
            "--defsym=FLASH_TUNING_PAGE_BYTES={}",
            staged.flash_tuning_page_bytes
        ))
        .arg(format!(
            "--defsym=ENTRY_LOOP_STEP_BYTES={}",
            staged.entry_loop_step_bytes
        ))
        .arg(format!(
            "--defsym=IMAGE_SEGMENT_ALIGNMENT_BYTES={}",
            staged.image_segment_alignment_bytes
        ))
        .arg(format!(
            "--defsym=STACK_ALIGNMENT_BYTES={}",
            staged.stack_alignment_bytes
        ))
        .arg(format!(
            "--defsym=RETAINED_ORIGIN={}",
            memory.retained.unwrap().origin()
        ))
        .arg(format!(
            "--defsym=SECOND_STAGE_LOADER_START={}",
            chain.second_stage_loader_start
        ))
        .arg(format!(
            "--defsym=BOOT_STAGE_WORD={}",
            profile.facts.boot_stage_word().unwrap()
        ))
        .arg(&object_path)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    drop((flash, shared));
    let linked = std::fs::read(&output).unwrap();
    oer_tools_image_checks::placement::bootstrap(memory.sram, memory.flash_xip, &linked).unwrap();
    if split {
        assert!(
            linked == FIXTURE_ELF,
            "bootstrap-loader.elf is not the shared script's link: copy {} over it (fixtures/README.md)",
            output.display()
        );
    }
    linked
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
    // On a mismatch the build stays, so that the assertion's `loader.elf`
    // can be copied over the fixture.
    let build = Build::new("toolchain-loader-mappings", OnFailure::Keep);
    for split in [false, true] {
        let directory = build.case(&format!("split-{split}"));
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
            assert_eq!(
                report,
                Some(oer_tools_image_report::placement::BootstrapLoader { mapped_segments: 2 })
            );
        } else {
            let error = result.unwrap_err().to_string();
            assert!(
                error.contains("requires 2 mapped ESP segments, found 1"),
                "{error}"
            );
        }
    }
}

/// Whether the one crate of the pinned Cargo's build of the manifest
/// `manifest`, under the facts driver `identity`'s flag, was compiled again
/// (not `fresh`).
fn compiled(manifest: &Path, target: &Path, identity: &str) -> bool {
    let cargo = oer_tools_repository_toolchain::program(Parent::test_owner(), Tool::Cargo).unwrap();
    let output = Command::new(cargo)
        .current_dir(root())
        .env_remove("RUSTFLAGS")
        .env_remove("RUSTC_WRAPPER")
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env(
            "CARGO_ENCODED_RUSTFLAGS",
            oer_tools_image_taken::driver_flag(identity),
        )
        .args([
            "build",
            "--offline",
            "--message-format=json",
            "--manifest-path",
        ])
        .arg(manifest)
        .arg("--target-dir")
        .arg(target)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let artifacts: Vec<serde_json::Value> = output
        .stdout
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .filter(|message: &serde_json::Value| message["reason"] == "compiler-artifact")
        .collect();
    assert_eq!(artifacts.len(), 1, "{artifacts:?}");
    artifacts[0]["fresh"] == false
}

#[test]
fn a_changed_facts_driver_compiles_a_reused_crate_again() {
    let build = Build::new("toolchain-driver-flag", OnFailure::Remove);
    let package = build.case("package");
    std::fs::write(
        package.join("Cargo.toml"),
        "[package]\nname = \"facts_driver_case\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n\
         [lib]\npath = \"lib.rs\"\n\n[workspace]\n",
    )
    .unwrap();
    std::fs::write(package.join("lib.rs"), "pub fn f() {}\n").unwrap();
    let (manifest, target) = (package.join("Cargo.toml"), build.case("target"));
    assert!(compiled(&manifest, &target, "driver-a"), "the first build");
    assert!(
        !compiled(&manifest, &target, "driver-a"),
        "the same driver reuses it"
    );
    // Another driver: Cargo's fingerprint of the unit's flags differs, so
    // the crate is compiled again in the same build, before any link.
    assert!(compiled(&manifest, &target, "driver-b"), "another driver");
}
