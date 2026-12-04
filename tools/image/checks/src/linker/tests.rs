use std::ffi::OsString;

use object::{
    Architecture, BinaryFormat, Endianness, SectionKind, SymbolFlags, SymbolKind, SymbolScope,
    write::{Object as WriteObject, Symbol, SymbolSection},
};

use super::*;

/// A RISC-V object whose zeroed-region sections are `PROGBITS`, as LLVM
/// emits named sections: one with a non-zero initializer, one with a
/// relocation and one of zero bytes.
fn object_with_initialized_zeroed_sections() -> Vec<u8> {
    let mut object = WriteObject::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let initialized = object.add_section(
        Vec::new(),
        b".psram.bss.data_in_zeroed".to_vec(),
        SectionKind::Data,
    );
    object.append_section_data(initialized, &[1, 2, 3, 4], 4);
    object.add_symbol(Symbol {
        name: b"NOT_ZERO".to_vec(),
        value: 0,
        size: 4,
        kind: SymbolKind::Data,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(initialized),
        flags: SymbolFlags::None,
    });
    let pointer = object.add_section(
        Vec::new(),
        b".dma.bss.self_pointer".to_vec(),
        SectionKind::Data,
    );
    object.append_section_data(pointer, &[0; 4], 4);
    let target = object.add_symbol(Symbol {
        name: b"SELF_POINTER".to_vec(),
        value: 0,
        size: 4,
        kind: SymbolKind::Data,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(pointer),
        flags: SymbolFlags::None,
    });
    object
        .add_relocation(
            pointer,
            object::write::Relocation {
                offset: 0,
                symbol: target,
                addend: 0,
                flags: object::RelocationFlags::Elf {
                    r_type: object::elf::R_RISCV_32,
                },
            },
        )
        .unwrap();
    let zero = object.add_section(
        Vec::new(),
        b".critical.bss.zero".to_vec(),
        SectionKind::Data,
    );
    object.append_section_data(zero, &[0; 64], 4);
    object.write().unwrap()
}

fn object_without_initialized_zeroed_sections() -> Vec<u8> {
    let mut object = WriteObject::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let zeroed = object.add_section(
        Vec::new(),
        b".critical.bss.zeroed".to_vec(),
        SectionKind::UninitializedData,
    );
    object.append_section_bss(zeroed, 16, 4);
    let zero = object.add_section(Vec::new(), b".psram.bss.zero".to_vec(), SectionKind::Data);
    object.append_section_data(zero, &[0; 32], 4);
    // Not a zeroed region: initialized data and a persistent region pass.
    let data = object.add_section(Vec::new(), b".data.value".to_vec(), SectionKind::Data);
    object.append_section_data(data, &[9; 8], 4);
    let noinit = object.add_section(
        Vec::new(),
        b".psram.noinit.flags".to_vec(),
        SectionKind::Data,
    );
    object.append_section_data(noinit, &[7; 8], 4);
    object.write().unwrap()
}

/// A GNU `ar` archive of `members`.
fn archive(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut archive = b"!<arch>\n".to_vec();
    for (name, data) in members {
        let header = format!(
            "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
            format!("{name}/"),
            0,
            0,
            0,
            644,
            data.len()
        );
        archive.extend_from_slice(header.as_bytes());
        archive.extend_from_slice(data);
        if data.len() % 2 == 1 {
            archive.push(b'\n');
        }
    }
    archive
}

#[test]
fn an_initializer_in_a_zeroed_region_fails_with_its_file_and_symbols() {
    let temporary = tempdir();
    let directory = temporary.path();
    let object = directory.join("bad.o");
    fs::write(&object, object_with_initialized_zeroed_sections()).unwrap();
    let violations = check_inputs(&[OsString::from(&object)], &zeroed()).unwrap();
    assert_eq!(violations.len(), 2, "{violations:?}");
    assert_eq!(violations[0].section, ".psram.bss.data_in_zeroed");
    assert_eq!(violations[0].nonzero_bytes, 4);
    assert_eq!(violations[0].symbols, ["NOT_ZERO"]);
    assert!(violations[0].file.ends_with("bad.o"));
    // A zero-byte initializer that holds an address is still one.
    assert_eq!(violations[1].section, ".dma.bss.self_pointer");
    assert_eq!(violations[1].nonzero_bytes, 0);
    assert_eq!(violations[1].relocations, 1);
}

#[test]
fn zero_initializers_and_sections_outside_zeroed_regions_pass() {
    let temporary = tempdir();
    let directory = temporary.path();
    let object = directory.join("good.o");
    fs::write(&object, object_without_initialized_zeroed_sections()).unwrap();
    assert_eq!(
        check_inputs(&[OsString::from(&object)], &zeroed()).unwrap(),
        []
    );
}

#[test]
fn archive_members_found_on_the_library_path_are_checked() {
    let temporary = tempdir();
    let directory = temporary.path();
    let bad = object_with_initialized_zeroed_sections();
    let good = object_without_initialized_zeroed_sections();
    fs::write(
        directory.join("libvendor.a"),
        archive(&[("good.o", &good), ("bad.o", &bad)]),
    )
    .unwrap();
    let arguments = [
        OsString::from("-L"),
        OsString::from(&directory),
        OsString::from("-lvendor"),
        OsString::from("-o"),
        OsString::from(directory.join("image.elf")),
    ];
    let violations = check_inputs(&arguments, &zeroed()).unwrap();
    // Both of the bad member's sections, none of the good member's.
    assert_eq!(violations.len(), 2, "{violations:?}");
    assert!(
        violations
            .iter()
            .all(|violation| violation.file.ends_with("libvendor.a(bad.o)")),
        "{violations:?}"
    );
}

/// What [`check_file`] answers for the input `name` of `data`, in memory.
fn inspected(name: &str, data: &[u8]) -> Result<Inspection, String> {
    let mut inspection = Inspection::default();
    check_file(name, data, &zeroed(), &mut inspection).map(|()| inspection)
}

/// A refusal that names `named` and says `why`.
fn refused(answer: Result<Inspection, String>, named: &str, why: &str) {
    let Err(error) = answer else {
        panic!("{named} passed the check unread");
    };
    assert!(error.starts_with(&format!("{named}: ")), "{error}");
    assert!(error.contains(why), "{error}");
}

#[test]
fn an_archive_that_cannot_be_read_is_refused_by_name() {
    let Err(error) = inspected("libbroken.a", b"!<arch>\nnot a member header") else {
        panic!("an unreadable archive passed as one without members");
    };
    assert!(error.contains("libbroken.a"), "{error}");
    let bad = object_with_initialized_zeroed_sections();
    let mut cut = archive(&[("bad.o", &bad), ("cut.o", &bad)]);
    cut.truncate(cut.len() - bad.len() / 2);
    refused(inspected("libcut.a", &cut), "libcut.a(cut.o)", "unreadable");
}

#[test]
fn an_object_that_cannot_be_parsed_is_refused_by_name() {
    let malformed = b"\x7fELF\x01\x01";
    refused(
        inspected("broken.o", malformed),
        "broken.o",
        "malformed ELF",
    );
    let good = object_without_initialized_zeroed_sections();
    refused(
        inspected(
            "libvendor.a",
            &archive(&[("good.o", &good), ("broken.o", malformed)]),
        ),
        "libvendor.a(broken.o)",
        "malformed ELF",
    );
}

#[test]
fn a_thin_archive_is_refused_by_its_member_names() {
    let mut thin = b"!<thin>\n".to_vec();
    thin.extend_from_slice(
        format!(
            "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
            "a.o/", 0, 0, 0, 644, 64
        )
        .as_bytes(),
    );
    refused(
        inspected("libthin.a", &thin),
        "libthin.a(a.o)",
        "thin archive",
    );
}

#[test]
fn a_bitcode_member_is_refused_by_name() {
    let bad = object_with_initialized_zeroed_sections();
    let bitcode: &[u8] = b"BC\xc0\xde\x35\x14\x00\x00";
    refused(
        inspected(
            "libvendor.a",
            &archive(&[("lto.bc", bitcode), ("bad.o", &bad)]),
        ),
        "libvendor.a(lto.bc)",
        "LLVM bitcode",
    );
    refused(inspected("lto.o", bitcode), "lto.o", "LLVM bitcode");
}

#[test]
fn an_input_that_is_no_elf_is_noted_as_a_script_and_checks_nothing() {
    let script = inspected("memory.x", b"MEMORY { }\n").unwrap();
    assert_eq!(
        script.notes,
        ["memory.x: not ELF, lld reads it as a linker script"]
    );
    assert!(script.violations.is_empty() && script.sections.is_empty());
    let bad = object_with_initialized_zeroed_sections();
    let archive = inspected(
        "libvendor.a",
        &archive(&[("notes.txt", b"text\n"), ("bad.o", &bad)]),
    )
    .unwrap();
    assert_eq!(
        archive.notes,
        ["libvendor.a(notes.txt): not ELF, no object lld takes from the archive"]
    );
    assert_eq!(
        archive.violations.len(),
        2,
        "the member after it is checked"
    );
}

#[test]
fn response_files_expand_with_gnu_quoting_and_nesting() {
    let temporary = tempdir();
    let directory = temporary.path();
    let inner = directory.join("inner.rsp");
    fs::write(&inner, "-Tlink.x\n").unwrap();
    let outer = directory.join("outer.rsp");
    fs::write(
        &outer,
        format!("-L\n/tmp/a\\ b\n\"quoted arg\"\n@{}\n", inner.display()),
    )
    .unwrap();
    let expanded =
        expand_response_files(vec![OsString::from(format!("@{}", outer.display()))]).unwrap();
    assert_eq!(expanded, ["-L", "/tmp/a b", "quoted arg", "-Tlink.x"]);
}

fn tempdir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

/// A `.bss.x` that LLVM emitted as `PROGBITS` with an initializer.
fn object_with_initialized_bss() -> Vec<u8> {
    let mut object = WriteObject::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let section = object.add_section(Vec::new(), b".bss.x".to_vec(), SectionKind::Data);
    object.append_section_data(section, &[0x5a; 4], 4);
    object.write().unwrap()
}

#[test]
fn an_initialized_bss_section_fails_the_link_before_the_real_linker_runs() {
    let temporary = tempdir();
    let directory = temporary.path();
    let object = directory.join("x.o");
    fs::write(&object, object_with_initialized_bss()).unwrap();
    let output = directory.join("image.elf");
    // `rust-lld` would write the output; a refused link never reaches it.
    let status = crate::linker::run(
        oer_tools_os_process::Parent::test_owner(),
        vec![
            OsString::from(&object),
            OsString::from("-o"),
            OsString::from(&output),
        ],
        &zeroed(),
    );
    assert_eq!(status, 1);
    assert!(!output.exists());
}

fn zeroed() -> Vec<String> {
    [
        ".psram.bss",
        ".psram.bss.*",
        ".bss",
        ".bss.*",
        ".dma.bss",
        ".dma.bss.*",
    ]
    .map(String::from)
    .to_vec()
}

#[test]
fn a_runtime_link_without_a_specification_fails_naming_the_bin() {
    let temporary = tempdir();
    let output = temporary.path().join("probe-dma");
    for script in [
        vec!["-Truntime/link.x"],
        vec!["-T", "runtime/link.x"],
        vec!["--script=runtime/link.x"],
        vec!["--script", "/checkout/linker/runtime/link.x"],
    ] {
        let response = temporary.path().join("link.rsp");
        fs::write(&response, script.join(" ")).unwrap();
        let mut arguments = expand_response_files(vec![
            format!("@{}", response.display()).into(),
            "-o".into(),
            output.clone().into(),
        ])
        .unwrap();
        let error = link(
            oer_tools_os_process::Parent::test_owner(),
            &mut arguments,
            &[],
            None,
            |_| panic!("a runtime without a specification must never reach LLD"),
        )
        .unwrap_err()
        .to_string();
        for required in [
            "probe-dma",
            strict::SPEC_ENV,
            "cargo fw build",
            "cargo fw probe",
            "cargo hil",
        ] {
            assert!(error.contains(required), "{error}");
        }
    }
    assert!(!output.exists());
    assert!(!temporary.path().join(strict::FRAGMENT).exists());
}

#[test]
fn a_nonruntime_link_ignores_the_specification_and_writes_no_fragment() {
    let temporary = tempdir();
    let directory = temporary.path();
    let input = directory.join("ordinary.o");
    let mut object = WriteObject::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = object.add_section(Vec::new(), b".text".to_vec(), SectionKind::Text);
    object.append_section_data(text, &0x00008067_u32.to_le_bytes(), 4); // ret
    object.add_symbol(Symbol {
        name: b"_start".to_vec(),
        value: 0,
        size: 4,
        kind: SymbolKind::Text,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(text),
        flags: SymbolFlags::None,
    });
    fs::write(&input, object.write().unwrap()).unwrap();
    fs::create_dir(directory.join("bootstrap")).unwrap();
    let script = directory.join("bootstrap/link.x");
    fs::write(
        &script,
        "ENTRY(_start)\nSECTIONS { .text 0x20000000 : { *(.text) } }\n",
    )
    .unwrap();
    let output = directory.join("ordinary.elf");
    let specification = directory.join(strict::SPEC_FILE);
    // Even an unreadable/malformed specification must be ignored for the
    // second bin of a package or a bootstrap using a different script.
    for contents in [None, Some("not an analysis specification")] {
        if let Some(contents) = contents {
            fs::write(&specification, contents).unwrap();
        }
        let mut arguments = vec![
            input.clone().into(),
            "-T".into(),
            script.clone().into(),
            "-o".into(),
            output.clone().into(),
        ];
        let original = arguments.clone();
        let status = link(
            oer_tools_os_process::Parent::test_owner(),
            &mut arguments,
            &[],
            Some(&specification),
            |arguments| {
                let result = std::process::Command::new(
                    oer_tools_repository_toolchain::lld(oer_tools_os_process::Parent::test_owner())
                        .unwrap(),
                )
                .args(arguments)
                .output()
                .unwrap();
                assert!(
                    result.status.success(),
                    "{}",
                    String::from_utf8_lossy(&result.stderr)
                );
                result.status.code().unwrap()
            },
        )
        .unwrap();
        assert_eq!(status, 0);
        assert_eq!(arguments, original);
        let bytes = fs::read(&output).unwrap();
        assert_eq!(
            oer_tools_analysis_elf::Elf::parse(&bytes)
                .unwrap()
                .address("_start"),
            Some(0x20000000)
        );
        assert!(!directory.join(strict::FRAGMENT).exists());
        assert!(!directory.join(strict::PLACEMENT).exists());
    }
}

#[test]
fn the_analysis_only_first_pass_omits_guards_until_the_bound_is_known() {
    for (chip, expected) in [("esp32s31", vec![0, 1])] {
        let directory = tempdir();
        let root = directory.path();
        for (path, text) in oer_chips_family_facts::tracked::FILES {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let spec = root.join(strict::SPEC_FILE);
        fs::write(
            &spec,
            toml::to_string(&strict::Spec {
                root: root.to_owned(),
                chip: chip.to_owned(),
                stack_policy: root.join("unused.toml"),
                irq_stacks: Vec::new(),
                irq_stack_margin_percent: None,
                task_stack_proven: false,
                harts: Vec::new(),
                irq_stack_guard: oer_tools_chip_profile::policy::IrqStackGuard::Placed,
                task_stack_reserve_bytes: None,
                hot: None,
            })
            .unwrap(),
        )
        .unwrap();
        let mut arguments = vec![
            OsString::from("-Truntime/link.x"),
            "-o".into(),
            root.join("runtime.elf").into(),
        ];
        let status = link(
            oer_tools_os_process::Parent::test_owner(),
            &mut arguments,
            &[],
            Some(&spec),
            |arguments| {
                let guards: Vec<_> = arguments
                    .iter()
                    .filter_map(|argument| argument.to_str())
                    .filter(|argument| argument.starts_with("--defsym=__runtime_cpu"))
                    .collect();
                assert_eq!(guards.len(), expected.len());
                for hart in &expected {
                    assert!(guards.contains(
                        &format!("--defsym=__runtime_cpu{hart}_irq_stack_guard_bytes=0").as_str()
                    ));
                }
                // Stop here: this test checks the contract handoff before any
                // analysis or output ELF is available.
                17
            },
        )
        .unwrap();
        assert_eq!(status, 17);
    }
}

#[test]
fn the_first_pass_links_the_hot_levels_the_image_takes() {
    for (chip, hot, expected) in [
        ("esp32s31", Some(2), [true, true, false]),
        ("esp32s31", None, [false, false, false]),
    ] {
        let directory = tempdir();
        let root = directory.path();
        for (path, text) in oer_chips_family_facts::tracked::FILES {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let spec = root.join(strict::SPEC_FILE);
        fs::write(
            &spec,
            toml::to_string(&strict::Spec {
                root: root.to_owned(),
                chip: chip.to_owned(),
                stack_policy: root.join("unused.toml"),
                irq_stacks: Vec::new(),
                irq_stack_margin_percent: None,
                task_stack_proven: false,
                harts: Vec::new(),
                irq_stack_guard: oer_tools_chip_profile::policy::IrqStackGuard::Placed,
                task_stack_reserve_bytes: None,
                hot: hot.map(|level| hot::Level::try_from(level).unwrap()),
            })
            .unwrap(),
        )
        .unwrap();
        let mut arguments = vec![
            OsString::from("-Truntime/link.x"),
            "-o".into(),
            root.join("runtime.elf").into(),
        ];
        let fragment = root.join(hot::FRAGMENT);
        let status = link(
            oer_tools_os_process::Parent::test_owner(),
            &mut arguments,
            &[],
            Some(&spec),
            |_| {
                // The fragment is in the linker's search path before the first
                // pass: the levels the image takes, and no other.
                let text = fs::read_to_string(&fragment).unwrap();
                for (level, taken) in (1..).zip(expected) {
                    assert_eq!(
                        text.contains(&format!(".hot.{level}.text :")),
                        taken,
                        "{text}"
                    );
                }
                17
            },
        )
        .unwrap();
        assert_eq!(status, 17);
    }
}

#[test]
fn folding_and_llvm_overrides_in_response_files_fail_before_lld_runs() {
    use crate::codegen::CodegenPrecondition;
    let directory = tempdir();
    let response = directory.path().join("nested.rsp");
    let outer = directory.path().join("outer.rsp");
    fs::write(&outer, format!("@{}", response.display())).unwrap();
    for flag in [
        "--icf=all",
        "--icf none",
        "-mllvm=-enable-machine-outliner=always",
        "--mllvm -pick-merged-source-locations",
        "--plugin-opt=-enable-machine-outliner=always",
    ] {
        fs::write(&response, flag).unwrap();
        let mut arguments =
            expand_response_files(vec![format!("@{}", outer.display()).into()]).unwrap();
        let error = link(
            oer_tools_os_process::Parent::test_owner(),
            &mut arguments,
            &[],
            None,
            |_| panic!("rejected link reached LLD"),
        )
        .unwrap_err();
        assert!(
            error.downcast_ref::<CodegenPrecondition>().is_some(),
            "{error}"
        );
    }
}

#[test]
fn ordinary_link_arguments_pass_through_the_codegen_guard() {
    let mut arguments = vec![
        OsString::from("--gc-sections"),
        OsString::from("-oimage.elf"),
    ];
    assert_eq!(
        link(
            oer_tools_os_process::Parent::test_owner(),
            &mut arguments,
            &[],
            None,
            |actual| {
                assert_eq!(actual, ["--gc-sections", "-oimage.elf"]);
                0
            }
        )
        .unwrap(),
        0
    );
}
