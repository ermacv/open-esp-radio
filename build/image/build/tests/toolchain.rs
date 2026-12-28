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
//! scripts, the S31's rendered `bootstrap.x` and its module's `module.x`
//! among them, from memfds.

use std::{
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

use oer_build_image_build::{
    compiler::rustflags, instrumentation::Instrumentation, target_features::TargetFeatures,
};
use oer_build_repository_toolchain::Tool;
use oer_os_process::Parent;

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
    let rustc = oer_build_repository_toolchain::program(Parent::test_owner(), Tool::Rustc).unwrap();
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

/// An image's flags leave no panic in an async function for a poll after its end; without the
/// one flag the same object has it.
#[test]
fn an_async_function_of_an_image_has_no_panic_for_a_poll_after_its_end() {
    let build = Build::new("toolchain-async-panic", OnFailure::Remove);
    let directory = build.case("out");
    let source = r#"
        #![no_std]
        use core::{future::Future, pin::Pin, task::{Context, Poll}};
        async fn twice(first: impl Future<Output = u32>) -> u32 { first.await.wrapping_mul(2) }
        pub fn made() -> impl Future<Output = u32> { twice(core::future::ready(4)) }
        #[inline(never)]
        pub fn poll(future: Pin<&mut dyn Future<Output = u32>>, cx: &mut Context<'_>) -> Poll<u32> {
            future.poll(cx)
        }
        pub fn both(cx: &mut Context<'_>) -> Poll<u32> {
            let mut future = core::pin::pin!(made());
            let _ = poll(future.as_mut(), cx);
            poll(future, cx)
        }
    "#;
    for panics in [false, true] {
        let mut flags = rustflags(
            Vec::new(),
            4096,
            Path::new("/unused-linker"),
            &Instrumentation::default(),
            TargetFeatures::NONE,
        )
        .unwrap();
        if panics {
            flags.retain(|flag| flag != "-Zasync-panic=no");
        }
        let object = directory.join(format!("resumed-{panics}.o"));
        flags.extend(["-C".into(), "opt-level=3".into(), "-o".into()]);
        flags.push(object.display().to_string());
        let output = rustc("resumed", source, &flags);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let object = std::fs::read(&object).unwrap();
        let name = b"async_fn_resumed";
        assert_eq!(
            object.windows(name.len()).any(|bytes| bytes == name),
            panics,
            "a call of the panic, by the object's symbols"
        );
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
        let object = oer_analysis_elf::Object::read(&bytes).unwrap();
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

/// The checks find a panic by the compiler's names of it. A program of one function a kind of
/// panic calls nothing else, so each name it asks for is one that the checks know, and the
/// handler that it defines too: a compiler that renames one fails here.
#[test]
fn the_pinned_compiler_names_each_panic_as_the_checks_know_it() {
    let build = Build::new("toolchain-panic-names", OnFailure::Remove);
    let object = build.case("out").join("panics.o");
    let source = r#"
        #![no_std]
        use core::cell::RefCell;
        #[panic_handler] fn handler(_: &core::panic::PanicInfo<'_>) -> ! { loop {} }
        pub struct Refused;
        impl core::fmt::Debug for Refused {
            fn fmt(&self, _: &mut core::fmt::Formatter<'_>) -> core::fmt::Result { Ok(()) }
        }
        #[inline(never)] pub fn text() { panic!("text") }
        #[inline(never)] pub fn add(x: u32, y: u32) -> u32 { x + y }
        #[inline(never)] pub fn divide(x: u32, y: u32) -> u32 { x / y }
        #[inline(never)] pub fn index(x: &[u32], at: usize) -> u32 { x[at] }
        #[inline(never)] pub fn from(x: &[u32], at: usize) -> &[u32] { &x[at..] }
        #[inline(never)] pub fn to(x: &[u32], at: usize) -> &[u32] { &x[..at] }
        #[inline(never)] pub fn unwrap(x: Option<u32>) -> u32 { x.unwrap() }
        #[inline(never)] pub fn expect(x: Option<u32>) -> u32 { x.expect("text") }
        #[inline(never)] pub fn unwrap_result(x: Result<u32, Refused>) -> u32 { x.unwrap() }
        #[inline(never)] pub fn borrow(x: &RefCell<u32>) -> u32 { *x.borrow() }
        #[inline(never)] pub fn borrow_mut(x: &RefCell<u32>) { *x.borrow_mut() = 1 }
    "#;
    let mut flags = rustflags(
        Vec::new(),
        4096,
        Path::new("/unused-linker"),
        &Instrumentation::default(),
        TargetFeatures::NONE,
    )
    .unwrap();
    flags.extend(
        [
            "--target",
            "riscv32imafc-unknown-none-elf",
            "-Copt-level=3",
            "-Coverflow-checks=on",
            "-Cpanic=abort",
            "-o",
        ]
        .map(str::to_owned),
    );
    flags.push(object.display().to_string());
    let output = rustc("panics", source, &flags);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let bytes = std::fs::read(object).unwrap();
    let object = oer_analysis_elf::Object::read(&bytes).unwrap();
    let (defined, asked): (Vec<_>, Vec<_>) = object
        .contents()
        .symbols()
        .filter(|symbol| symbol.global && !symbol.name.is_empty())
        .partition(|symbol| symbol.defined());
    let handlers = defined
        .iter()
        .filter(|symbol| oer_build_image_checks::panics::panic_handler(&symbol.demangled()));
    assert_eq!(
        handlers.count(),
        1,
        "the handler, as the compiler exports it"
    );
    let asked: std::collections::BTreeSet<String> =
        asked.iter().map(|symbol| symbol.demangled()).collect();
    let unknown: Vec<_> = asked
        .iter()
        .filter(|name| !oer_build_image_checks::panics::panic_entry(name))
        .collect();
    assert_eq!(unknown, Vec::<&String>::new(), "of {asked:#?}");
    // The arithmetic's, the index's, the slice's, the two options', the result's and the two
    // cells', and that of a text.
    assert!(asked.len() >= 10, "{asked:#?}");
}

/// The harts' extensions reach the code by an image's flags, and the compiler says nothing of
/// them: a name that it does not know would be a warning today and an error one day.
#[test]
fn the_harts_extensions_reach_the_code_without_a_word_of_the_compilers() {
    let build = Build::new("toolchain-extensions", OnFailure::Remove);
    let object = build.case("out").join("extensions.o");
    let source = r#"
        #![no_std]
        unsafe extern "C" { safe fn other(x: u32) -> u32; }
        #[unsafe(no_mangle)]
        pub extern "C" fn keeps(x: u32, y: u32) -> u32 { other(x) ^ other(y) ^ x ^ y }
    "#;
    let mut flags = rustflags(
        Vec::new(),
        4096,
        Path::new("/unused-linker"),
        &Instrumentation::default(),
        TargetFeatures::of(
            "rv32imafc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp_zcmt",
            oer_build_chip_facts::MisalignedAccess::Fast,
            "riscv32imafc-unknown-none-elf",
        )
        .unwrap(),
    )
    .unwrap();
    flags.extend(
        [
            "--target",
            "riscv32imafc-unknown-none-elf",
            "-Copt-level=s",
            "-o",
        ]
        .map(str::to_owned),
    );
    flags.push(object.display().to_string());
    let output = rustc("extensions", source, &flags);
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    let bytes = std::fs::read(object).unwrap();
    let object = oer_analysis_elf::Object::read(&bytes).unwrap();
    let pushes = object
        .contents()
        .sections()
        .filter(|section| section.executable)
        .flat_map(|section| section.data.first_chunk::<2>())
        .filter(|first| u16::from_le_bytes(**first) & 0xff03 == 0xb802)
        .count();
    assert_eq!(pushes, 1, "the function begins with `cm.push` of Zcmp");
}

/// Of the harts' names LLVM alone has those of `LLVM_ALONE`: rustc lists what it knows first and
/// what is LLVM's behind it.
#[test]
fn a_name_goes_by_llvms_flag_only_while_rustc_does_not_know_it() {
    let rustc = oer_build_repository_toolchain::program(Parent::test_owner(), Tool::Rustc).unwrap();
    let output = Command::new(rustc)
        .current_dir(root())
        .args(["--print", "target-features"])
        .args(["--target", "riscv32imafc-unknown-none-elf"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    let (rustcs, llvms) = text
        .split_once("Code-generation features supported by LLVM")
        .unwrap();
    let names = |part: &str| -> Vec<String> {
        part.lines()
            .filter_map(|line| line.strip_prefix("    ")?.split_whitespace().next())
            .map(str::to_owned)
            .collect()
    };
    let (rustcs, llvms) = (names(rustcs), names(llvms));
    assert!(rustcs.contains(&"zcb".to_owned()), "{rustcs:?}");
    for name in oer_build_image_build::target_features::LLVM_ALONE {
        let name = name.text().to_owned();
        assert!(llvms.contains(&name), "LLVM has no {name}");
        assert!(
            !rustcs.contains(&name),
            "rustc knows {name}: it leaves `LLVM_ALONE`"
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
            oer_build_chip_facts::MisalignedAccess::Fast,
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
    use oer_analysis_riscv_program::rv32;
    let bytes = std::fs::read(object).unwrap();
    let object = oer_analysis_elf::Object::read(&bytes).unwrap();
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
/// ESP-IDF application descriptor and read-only `payload` octets and tuning
/// reference inputs of `profile`'s sizes. The committed
/// `src/staged/fixtures/bootstrap-loader.elf` is its link by
/// [`loader_fixture`] for the esp32s31 profile
/// (`src/staged/fixtures/README.md`).
fn loader_object(
    profile: &oer_build_chip_profile::Profile,
    trap_alignment: u64,
    (payload, ram): (usize, usize),
) -> Vec<u8> {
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
    // Behind the entry's four octets, so that its alignment alone puts it on its boundary.
    let trap = object.add_section(vec![], b".text.trap".to_vec(), SectionKind::Text);
    let at = object.append_section_data(trap, &0x0000_006f_u32.to_le_bytes(), trap_alignment);
    object.add_symbol(Symbol {
        name: b"_bootstrap_trap".to_vec(),
        value: at,
        size: 4,
        kind: SymbolKind::Text,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(trap),
        flags: SymbolFlags::None,
    });
    if ram > 0 {
        let rest = object.add_section(vec![], b".text.rest".to_vec(), SectionKind::Text);
        object.append_section_data(rest, &vec![0x13; ram], 4);
    }
    let mut descriptor = vec![0; 256];
    descriptor[..4].copy_from_slice(&0xabcd5432_u32.to_le_bytes());
    descriptor[180] = 16;
    let staged = profile.facts.staged.as_ref().unwrap();
    for (name, bytes) in [
        (".flash.appdesc", descriptor),
        (".psram.runtime.payload", vec![0x31; payload]),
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

/// The octets of the fixture's payload, and of its code in the RAM beside the entry and the trap.
const PAYLOAD: (usize, usize) = (64, 0);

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
    profile: &oer_build_chip_profile::Profile,
    split: bool,
) -> Vec<u8> {
    let interrupts = profile.facts.interrupts.as_ref().unwrap();
    let alignment = u64::from(interrupts.mtvec_alignment_bytes);
    let result = link_loader(directory, profile, split, alignment, PAYLOAD);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let output = directory.join("loader.elf");
    let linked = std::fs::read(&output).unwrap();
    let memory = profile.facts.memory.as_ref().unwrap();
    oer_build_image_checks::placement::bootstrap(memory.sram, memory.flash_xip, &linked).unwrap();
    if split {
        assert!(
            linked == FIXTURE_ELF,
            "bootstrap-loader.elf is not the shared script's link: copy {} over it (fixtures/README.md)",
            output.display()
        );
    }
    linked
}

/// lld's run of [`loader_fixture`], its exception entry aligned to `trap_alignment`, with `payload` and `ram` octets of
/// its payload and of code in the RAM.
fn link_loader(
    directory: &Path,
    profile: &oer_build_chip_profile::Profile,
    split: bool,
    trap_alignment: u64,
    sizes: (usize, usize),
) -> std::process::Output {
    let object = loader_object(profile, trap_alignment, sizes);
    let memory = profile.facts.memory.as_ref().unwrap();
    let staged = profile.facts.staged.as_ref().unwrap();
    // The bootstrap's script is the subject: the chip's rendered one,
    // its module's part held beside it.
    let (scripts, _) = oer_build_chip_render::script::tracked("esp32s31").unwrap();
    let (module, module_path) = held("module", scripts.module.as_bytes());
    let include = "INCLUDE \"module.x\"\n";
    let entry = scripts.bootstrap;
    assert_eq!(entry.matches(include).count(), 1);
    let script = if split {
        entry.replace(include, &format!("INCLUDE \"{}\"\n", module_path.display()))
    } else {
        format!(
            "OUTPUT_ARCH(riscv)\nENTRY(_start)\nMEMORY {{ SRAM (rwx) : ORIGIN = {}, LENGTH = {}\n FLASH_XIP (r) : ORIGIN = {}, LENGTH = {}\n PSRAM (rw) : ORIGIN = {}, LENGTH = {}\n RETAINED (rw) : ORIGIN = {}, LENGTH = {} }}\n\
             SECTIONS {{ .text : {{ *(.text*) }} > SRAM\n .flash.appdesc : {{ *(.flash.appdesc) }} > FLASH_XIP\n .payload.rodata : {{ *(.psram.runtime.payload) *(.flash_tuning.reference) }} > FLASH_XIP }}\n",
            memory.sram.origin(),
            memory.sram.length(),
            memory.flash_xip.origin() + staged.image_segment_header_bytes,
            memory.flash_xip.length() - staged.image_segment_header_bytes,
            memory.psram.unwrap().origin(),
            memory.psram.unwrap().length(),
            memory.retained.unwrap().origin(),
            memory.retained.unwrap().length(),
        )
    };
    let (_object, object_path) = held("loader-object", &object);
    let (_script, script_path) = held("loader-script", script.as_bytes());
    let output = directory.join("loader.elf");
    let result = Command::new(oer_build_repository_toolchain::lld(Parent::test_owner()).unwrap())
        .current_dir(root())
        .arg("-T")
        .arg(script_path)
        .arg(&object_path)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    drop(module);
    result
}

/// A hart enters an exception below an entry that is off its boundary: no such image links.
#[test]
fn the_link_refuses_an_exception_entry_off_its_boundary() {
    let profile = oer_build_chip_profile::Profile::tracked("esp32s31").unwrap();
    let build = Build::new("toolchain-loader-trap", OnFailure::Remove);
    let refused = link_loader(&build.case("off"), &profile, true, 4, PAYLOAD);
    let said = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success());
    assert!(
        said.contains("the exception entry _bootstrap_trap lies off mtvec's alignment"),
        "{said}"
    );
}

/// The bundle a loader's image is encoded into.
fn loader_bundle(
    directory: &Path,
    profile: &oer_build_chip_profile::Profile,
) -> oer_build_image_bundle::ImageBundle {
    oer_build_image_bundle::ImageBundle::new(
        directory,
        profile,
        std::collections::BTreeMap::from([
            (oer_build_image_bundle::Content::Bootloader, 0x2000),
            (oer_build_image_bundle::Content::PartitionTable, 0x8000),
            (oer_build_image_bundle::Content::Application, 0x10000),
        ]),
        oer_build_image_bundle::Start::Reset,
        oer_build_image_bundle::Build::Package(oer_build_image_bundle::BuildChoice {
            features: Vec::new(),
            default_features: true,
            instrumentation: Vec::new(),
        }),
    )
}

/// The packer lengthens a mapped segment that ends on a page, or just past one,
/// into that page; the segment behind it still lies where the script laid it.
#[test]
fn a_payload_that_ends_about_a_page_is_encoded_with_each_segment_in_its_place() {
    let profile = oer_build_chip_profile::Profile::tracked("esp32s31").unwrap();
    let (stage, _) = oer_build_chip_boot_chain::tracked::second_stage("esp32s31").unwrap();
    let table = oer_build_chip_boot_chain::partitions::read(
        &mut oer_build_chip_boot_chain::tracked::Tracked,
        "esp32s31",
        16 << 20,
    )
    .unwrap();
    let staged = profile.facts.staged.as_ref().unwrap();
    let alignment = u64::from(
        profile
            .facts
            .interrupts
            .as_ref()
            .unwrap()
            .mtvec_alignment_bytes,
    );
    // What lies in the first page before the payload: the headers and the
    // application's descriptor.
    let before = staged.image_segment_header_bytes as usize + 256;
    let page = staged.mmu_page_bytes as usize - before;
    let build = Build::new("toolchain-loader-page", OnFailure::Remove);
    // The octets by which the payload ends past the page, less than none for before it.
    for past in [-5_isize, -4, -3, -1, 0, 1, 4, 0x23, 0x24, 0x25] {
        let payload = page.checked_add_signed(past).unwrap();
        let directory = build.case(&format!("payload-{payload}"));
        let linked = link_loader(&directory, &profile, true, alignment, (payload, 0));
        assert!(
            linked.status.success(),
            "{past}: {}",
            String::from_utf8_lossy(&linked.stderr)
        );
        let bytes = std::fs::read(directory.join("loader.elf")).unwrap();
        let encoded = oer_build_image_build::staged::encode_application(
            &profile,
            &stage,
            &table,
            &bytes,
            &loader_bundle(&directory, &profile),
        );
        let (_, report) = encoded.unwrap_or_else(|error| panic!("{past}: {error}"));
        assert_eq!(
            report,
            Some(oer_build_image_report::placement::BootstrapLoader { mapped_segments: 2 }),
            "{past}"
        );
    }
}

/// The packer fills the pages between two mapped segments with the RAM's octets. However many are left of the way
/// behind them, also too few for the header of one record more, the second mapped segment lies where the script
/// laid it, and the RAM has each of its octets.
#[test]
fn a_gap_that_the_ram_nearly_fills_is_encoded_with_each_segment_in_its_place() {
    let profile = oer_build_chip_profile::Profile::tracked("esp32s31").unwrap();
    let (stage, _) = oer_build_chip_boot_chain::tracked::second_stage("esp32s31").unwrap();
    let table = oer_build_chip_boot_chain::partitions::read(
        &mut oer_build_chip_boot_chain::tracked::Tracked,
        "esp32s31",
        16 << 20,
    )
    .unwrap();
    let staged = profile.facts.staged.as_ref().unwrap();
    let interrupts = profile.facts.interrupts.as_ref().unwrap();
    let alignment = u64::from(interrupts.mtvec_alignment_bytes);
    let header = staged.image_segment_header_bytes as usize;
    // A payload that ends this far before a page, with the word that the script ends it by.
    let short = 0x400;
    let payload = staged.mmu_page_bytes as usize - header - 256 - short - 4;
    let build = Build::new("toolchain-loader-gap", OnFailure::Remove);
    let code = |name: &str, ram| {
        let directory = build.case(name);
        let linked = link_loader(&directory, &profile, true, alignment, (payload, ram));
        assert!(
            linked.status.success(),
            "{}",
            String::from_utf8_lossy(&linked.stderr)
        );
        let bytes = std::fs::read(directory.join("loader.elf")).unwrap();
        let elf = oer_analysis_elf::Executable::read(&bytes).unwrap();
        let code = elf.section_by_name(".text").unwrap().data.to_vec();
        (directory, bytes, code)
    };
    let (_, _, least) = code("least", 4);
    let mut refused = Vec::new();
    for left in (0..=40).step_by(4) {
        // Its record's header, and the header of the mapped segment.
        let ram = short + header - 8 - 8 - left;
        let (directory, bytes, code) = code(&format!("left-{left}"), 4 + ram - least.len());
        assert_eq!(code.len(), ram);
        let encoded = oer_build_image_build::staged::encode_application(
            &profile,
            &stage,
            &table,
            &bytes,
            &loader_bundle(&directory, &profile),
        );
        match encoded {
            Ok((_, report)) => assert_eq!(
                report,
                Some(oer_build_image_report::placement::BootstrapLoader { mapped_segments: 2 }),
                "{left}"
            ),
            Err(error) => refused.push((left, error.to_string())),
        }
    }
    assert!(refused.is_empty(), "{refused:#?}");
}

#[test]
fn the_shared_script_encodes_two_read_only_mappings_and_the_loader_rejects_one() {
    let profile = oer_build_chip_profile::Profile::tracked("esp32s31").unwrap();
    let (stage, _) = oer_build_chip_boot_chain::tracked::second_stage("esp32s31").unwrap();
    let table = oer_build_chip_boot_chain::partitions::read(
        &mut oer_build_chip_boot_chain::tracked::Tracked,
        "esp32s31",
        16 << 20,
    )
    .unwrap();
    // On a mismatch the build stays, so that the assertion's `loader.elf`
    // can be copied over the fixture.
    let build = Build::new("toolchain-loader-mappings", OnFailure::Keep);
    for split in [false, true] {
        let directory = build.case(&format!("split-{split}"));
        let bytes = loader_fixture(&directory, &profile, split);
        let bundle = loader_bundle(&directory, &profile);
        let result = oer_build_image_build::staged::encode_application(
            &profile, &stage, &table, &bytes, &bundle,
        );
        if split {
            let (_, report) = result.unwrap();
            assert_eq!(
                report,
                Some(oer_build_image_report::placement::BootstrapLoader { mapped_segments: 2 })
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
    let cargo = oer_build_repository_toolchain::program(Parent::test_owner(), Tool::Cargo).unwrap();
    let output = Command::new(cargo)
        .current_dir(root())
        .env_remove("RUSTFLAGS")
        .env_remove("RUSTC_WRAPPER")
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env(
            "CARGO_ENCODED_RUSTFLAGS",
            oer_build_image_taken::driver_flag(identity),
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
