use std::ffi::OsString;

use oer_host_os_files::Memory;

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
    declare(&mut object, HARTS);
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
    declare(&mut object, HARTS);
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
    let fs = Memory::new();
    let object = Path::new("/link/bad.o");
    fs.put(object, &object_with_initialized_zeroed_sections())
        .unwrap();
    let violations = check_inputs(&fs, &[OsString::from(object)], &zeroed(), harts()).unwrap();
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
    let fs = Memory::new();
    let object = Path::new("/link/good.o");
    fs.put(object, &object_without_initialized_zeroed_sections())
        .unwrap();
    assert_eq!(
        check_inputs(&fs, &[OsString::from(object)], &zeroed(), harts()).unwrap(),
        []
    );
}

#[test]
fn archive_members_found_on_the_library_path_are_checked() {
    let fs = Memory::new();
    let directory = Path::new("/link");
    let bad = object_with_initialized_zeroed_sections();
    let good = object_without_initialized_zeroed_sections();
    fs.put(
        &directory.join("libvendor.a"),
        &archive(&[("good.o", &good), ("bad.o", &bad)]),
    )
    .unwrap();
    // A library of the same name earlier on the path that is a directory
    // is no input.
    fs.create_dir(Path::new("/empty")).unwrap();
    fs.create_dir(Path::new("/empty/libvendor.a")).unwrap();
    let arguments = [
        OsString::from("-L/empty"),
        OsString::from("-L"),
        OsString::from(directory),
        OsString::from("-lvendor"),
        OsString::from("-o"),
        OsString::from(directory.join("image.elf")),
    ];
    let violations = check_inputs(&fs, &arguments, &zeroed(), harts()).unwrap();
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
    check_file(name, data, &zeroed(), harts(), &mut inspection).map(|()| inspection)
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
    let fs = Memory::new();
    fs.put(Path::new("/link/inner.rsp"), b"-Tlink.x\n").unwrap();
    fs.put(
        Path::new("/link/outer.rsp"),
        b"-L\n/tmp/a\\ b\n\"quoted arg\"\n@/link/inner.rsp\n",
    )
    .unwrap();
    let expanded = expand_response_files(&fs, vec![OsString::from("@/link/outer.rsp")]).unwrap();
    assert_eq!(expanded, ["-L", "/tmp/a b", "quoted arg", "-Tlink.x"]);
    // A response file that names itself ends at the nesting limit.
    fs.put(Path::new("/link/loop.rsp"), b"@/link/loop.rsp")
        .unwrap();
    let error = expand_response_files(&fs, vec![OsString::from("@/link/loop.rsp")]).unwrap_err();
    assert!(error.contains("deeper than 16"), "{error}");
    let error = expand_response_files(&fs, vec![OsString::from("@/link/gone.rsp")]).unwrap_err();
    assert!(error.contains("/link/gone.rsp"), "{error}");
}

/// A `.bss.x` that LLVM emitted as `PROGBITS` with an initializer.
fn object_with_initialized_bss() -> Vec<u8> {
    let mut object = WriteObject::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let section = object.add_section(Vec::new(), b".bss.x".to_vec(), SectionKind::Data);
    object.append_section_data(section, &[0x5a; 4], 4);
    declare(&mut object, HARTS);
    object.write().unwrap()
}

#[test]
fn an_initialized_bss_section_fails_the_link_before_the_real_linker_runs() {
    let fs = Memory::new();
    let object = Path::new("/link/x.o");
    fs.put(object, &object_with_initialized_bss()).unwrap();
    let output = Path::new("/link/image.elf");
    // `rust-lld` would start under the test's parent and write the output;
    // a refused link never reaches it.
    let parent = oer_host_os_process::Parent::test_owner();
    let status = crate::linker::run(
        parent,
        &fs,
        &std::time::Duration::default,
        vec![
            OsString::from(object),
            OsString::from("-o"),
            OsString::from(output),
        ],
        &zeroed(),
        &Handed {
            harts_isa: Some(HARTS.to_owned()),
            ..Handed::default()
        },
    );
    assert_eq!(status, 1);
    assert_eq!(fs.kind(output).unwrap(), None);
}

#[test]
fn a_link_without_the_harts_isa_is_refused_before_the_real_linker_runs() {
    let fs = Memory::new();
    let object = Path::new("/link/x.o");
    fs.put(object, &object_without_initialized_zeroed_sections())
        .unwrap();
    let output = Path::new("/link/image.elf");
    let link = |handed: &Handed| {
        crate::linker::run(
            oer_host_os_process::Parent::test_owner(),
            &fs,
            &std::time::Duration::default,
            vec![
                OsString::from(object),
                OsString::from("-o"),
                OsString::from(output),
            ],
            &zeroed(),
            handed,
        )
    };
    assert_eq!(link(&Handed::default()), 1);
    // A string that is no ISA string is refused alike.
    let unreadable = Handed {
        harts_isa: Some("rv32imaM".to_owned()),
        ..Handed::default()
    };
    assert_eq!(link(&unreadable), 1);
    assert_eq!(fs.kind(output).unwrap(), None);
}

#[test]
fn the_handed_runtime_link_file_adds_its_arguments_and_a_missing_one_is_refused() {
    let fs = Memory::new();
    let file = Path::new("/target/runtime-link.args");
    fs.put(file, b"-Tlink.x\n\n-L/layout\n").unwrap();
    let mut arguments = vec![OsString::from("x.o")];
    runtime_link(&fs, None, &mut arguments).unwrap();
    assert_eq!(arguments, ["x.o"]);
    runtime_link(&fs, Some(file), &mut arguments).unwrap();
    assert_eq!(arguments, ["x.o", "-Tlink.x", "-L/layout"]);
    let error = runtime_link(&fs, Some(Path::new("/target/gone")), &mut arguments).unwrap_err();
    assert!(error.contains("/target/gone"), "{error}");
}

/// The harts' ISA of these tests.
const HARTS: &str = "rv32imac";

fn harts() -> Harts<'static> {
    Harts::read(HARTS).unwrap()
}

/// `object` declares `isa` as a compiler does: a `.riscv.attributes`
/// section with the `riscv` vendor's file-scoped `Tag_RISCV_arch`.
///
/// SOURCE: the RISC-V ELF psABI, "Attributes": format version `A`, a
/// sub-section's length (itself included) and vendor, then `Tag_File` (1)
/// with its length and the tags, `Tag_RISCV_arch` (5) a NUL-terminated
/// string.
fn declare(object: &mut WriteObject<'_>, isa: &str) {
    let mut tags = vec![5];
    tags.extend_from_slice(isa.as_bytes());
    tags.push(0);
    let mut file = vec![1];
    file.extend_from_slice(&u32::try_from(tags.len() + 5).unwrap().to_le_bytes());
    file.extend_from_slice(&tags);
    let mut vendor = b"riscv\0".to_vec();
    vendor.extend_from_slice(&file);
    let mut data = vec![b'A'];
    data.extend_from_slice(&u32::try_from(vendor.len() + 4).unwrap().to_le_bytes());
    data.extend_from_slice(&vendor);
    let section = object.add_section(
        Vec::new(),
        b".riscv.attributes".to_vec(),
        SectionKind::Other,
    );
    object.section_mut(section).flags = object::SectionFlags::Elf {
        sh_type: object::elf::SHT_RISCV_ATTRIBUTES,
        sh_flags: object::elf::SectionFlags(0),
    };
    object.append_section_data(section, &data, 1);
}

/// An object that declares `isa`, or none.
fn object_declaring(isa: Option<&str>) -> Vec<u8> {
    let mut object = WriteObject::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = object.add_section(Vec::new(), b".text".to_vec(), SectionKind::Text);
    object.append_section_data(text, &0x0000_8067_u32.to_le_bytes(), 4);
    if let Some(isa) = isa {
        declare(&mut object, isa);
    }
    object.write().unwrap()
}

#[test]
fn an_object_that_declares_an_extension_the_harts_lack_is_refused_by_name() {
    // `zbb`, and `f` with what it implies: none the harts' `rv32imac` hold.
    let object = object_declaring(Some("rv32imafc_zbb"));
    refused(
        inspected("x.o", &object),
        "x.o",
        "outside the harts' `rv32imac`",
    );
    let error = inspected("x.o", &object).err().unwrap();
    for name in ["f", "zicsr", "zcf", "zbb"] {
        assert!(error.contains(name), "{error}");
    }
    // Another width is refused, though RV64I's names are the harts'.
    refused(
        inspected("wide.o", &object_declaring(Some("rv64imac"))),
        "wide.o",
        "of another width or base",
    );
}

#[test]
fn an_object_that_declares_no_architecture_is_refused_by_name_and_member() {
    let undeclared = object_declaring(None);
    refused(
        inspected("x.o", &undeclared),
        "x.o",
        "declares no architecture",
    );
    let good = object_declaring(Some(HARTS));
    refused(
        inspected(
            "libvendor.a",
            &archive(&[("good.o", &good), ("bare.o", &undeclared)]),
        ),
        "libvendor.a(bare.o)",
        "declares no architecture",
    );
}

/// An object as `rustc` writes an rlib's metadata member: one excluded,
/// unallocated section, no symbol but the null one, no architecture.
fn metadata_object() -> WriteObject<'static> {
    let mut object = WriteObject::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let section = object.add_section(Vec::new(), b".rmeta".to_vec(), SectionKind::Other);
    object.section_mut(section).flags = object::SectionFlags::Elf {
        sh_type: object::elf::SHT_PROGBITS,
        sh_flags: object::elf::SHF_EXCLUDE,
    };
    object.append_section_data(section, b"rust", 1);
    object
}

/// The compiler's own metadata comes with `compiler_builtins` at every link: nothing is told of it by its name alone,
/// and only where it holds nothing.
#[test]
fn the_metadata_that_the_compiler_leaves_in_an_rlib_is_passed_over_by_its_name() {
    let empty = metadata_object().write().unwrap();
    let members = [("lib.rmeta", &empty), ("lib.rmeta-link", &empty)];
    let inspection = inspected(
        "libcompiler_builtins.rlib",
        &archive(&members.map(|(name, bytes)| (name, bytes.as_slice()))),
    );
    assert!(inspection.unwrap().notes.is_empty());
    let mut holds = metadata_object();
    let data = holds.add_section(Vec::new(), b".rodata".to_vec(), SectionKind::ReadOnlyData);
    holds.append_section_data(data, &[1], 1);
    refused(
        inspected(
            "libcore.rlib",
            &archive(&[("lib.rmeta", &holds.write().unwrap())]),
        ),
        "libcore.rlib(lib.rmeta)",
        "declares no architecture",
    );
}

#[test]
fn an_object_that_puts_nothing_into_the_image_is_noted_not_held() {
    let empty = metadata_object().write().unwrap();
    let inspection = inspected("libcore.rlib", &archive(&[("other.o", &empty)])).unwrap();
    assert_eq!(inspection.notes.len(), 1, "{:?}", inspection.notes);
    assert!(
        inspection.notes[0].starts_with("libcore.rlib(other.o): no allocated section"),
        "{:?}",
        inspection.notes
    );
    // One allocated section: a byte in the image, so it is held.
    let mut allocated = metadata_object();
    let data = allocated.add_section(Vec::new(), b".rodata".to_vec(), SectionKind::ReadOnlyData);
    allocated.append_section_data(data, &[1], 1);
    refused(
        inspected("x.o", &allocated.write().unwrap()),
        "x.o",
        "declares no architecture",
    );
    // One defined absolute symbol: an address in the image, so it is held.
    let mut absolute = metadata_object();
    absolute.add_symbol(Symbol {
        name: b"ADDRESS".to_vec(),
        value: 0x4000_0000,
        size: 0,
        kind: SymbolKind::Data,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Absolute,
        flags: SymbolFlags::None,
    });
    refused(
        inspected("x.o", &absolute.write().unwrap()),
        "x.o",
        "declares no architecture",
    );
}

#[test]
fn an_object_that_writes_a_name_the_isa_reader_does_not_know_is_refused() {
    refused(
        inspected("x.o", &object_declaring(Some("rv32imac_xmadeup"))),
        "x.o",
        "whose `xmadeup` the ISA reader does not know",
    );
    refused(
        inspected("x.o", &object_declaring(Some("rv32imaM"))),
        "x.o",
        "no ISA string",
    );
}

#[test]
fn two_strings_of_the_harts_set_both_pass() {
    // As the harts' facts write it, and as a compiler writes it, with
    // versions and the names `m`, `a` and `c` imply.
    for isa in [
        HARTS,
        "rv32i2p1_m2p0_a2p1_c2p0_zmmul1p0_zaamo1p0_zalrsc1p0_zca1p0",
    ] {
        assert!(
            inspected("x.o", &object_declaring(Some(isa))).is_ok(),
            "{isa}"
        );
    }
    // A name made wholly of the harts' parts is theirs: `rv32imac` holds
    // `a` by Zaamo and Zalrsc, and the images' compiler writes `b` and
    // `zce` beside their parts.
    assert!(inspected("x.o", &object_declaring(Some("rv32im_zaamo_zalrsc_zca"))).is_ok());
    let images = Harts::read("rv32imafc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp_zcmt").unwrap();
    let object = object_declaring(Some(
        "rv32i2p1_m2p0_a2p1_f2p2_c2p0_b1p0_zicsr2p0_zifencei2p0_zmmul1p0_zaamo1p0_zalrsc1p0_\
         zca1p0_zcb1p0_zce1p0_zcf1p0_zcmp1p0_zcmt1p0_zba1p0_zbb1p0_zbs1p0",
    ));
    let mut inspection = Inspection::default();
    assert!(check_file("x.o", &object, &zeroed(), images, &mut inspection).is_ok());
    // An object that holds less than the harts passes too.
    assert!(inspected("x.o", &object_declaring(Some("rv32im"))).is_ok());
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
    let fs = Memory::new();
    let directory = Path::new("/link");
    let output = directory.join("probe-dma");
    for script in [
        vec!["-Truntime.x"],
        vec!["-T", "runtime.x"],
        vec!["--script=runtime.x"],
        vec!["--script", "/checkout/linker/runtime.x"],
    ] {
        let response = directory.join("link.rsp");
        fs.put(&response, script.join(" ").as_bytes()).unwrap();
        let mut arguments = expand_response_files(
            &fs,
            vec![
                format!("@{}", response.display()).into(),
                "-o".into(),
                output.clone().into(),
            ],
        )
        .unwrap();
        let error = link(
            oer_host_os_process::Parent::test_owner(),
            &fs,
            &mut oer_build_image_report::steps::Laps::start(&std::time::Duration::default),
            &mut arguments,
            strict::InputSections {
                code: &[],
                data: &[],
            },
            Analysis {
                spec: None,
                stack_sizes: &[],
            },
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
    // Only the response file is in the directory: no output, no fragment.
    assert_eq!(fs.names(directory).unwrap(), ["link.rsp"]);
}

#[test]
fn a_failed_link_names_the_sections_that_the_image_put_into_the_sram() {
    use oer_build_chip_facts::RuntimeRegion;
    use oer_build_chip_profile::image_sections::ImageSections;
    let mut sections = ImageSections {
        data: Some(RuntimeRegion::Psram),
        ..ImageSections::default()
    };
    // The linker has said its cause, and the image has no part in it.
    assert_eq!(failed(3, sections).unwrap(), 3);
    sections.text = Some(RuntimeRegion::Sram);
    sections.bss = Some(RuntimeRegion::Sram);
    let error = failed(3, sections).unwrap_err().to_string();
    assert!(
        error.contains("puts `.text`, `.bss` into the SRAM"),
        "{error}"
    );
}

#[test]
fn a_nonruntime_link_ignores_the_specification_and_writes_no_fragment() {
    let fs = Memory::new();
    let directory = Path::new("/link");
    let input = directory.join("ordinary.o");
    fs.put(&input, &object_without_initialized_zeroed_sections())
        .unwrap();
    let script = directory.join("bootstrap.x");
    fs.put(
        &script,
        b"ENTRY(_start)\nSECTIONS { .text 0x20000000 : { *(.text) } }\n",
    )
    .unwrap();
    let output = directory.join("ordinary.elf");
    let specification = directory.join(strict::SPEC_FILE);
    // Even an unreadable/malformed specification must be ignored for the
    // second bin of a package or a bootstrap using a different script.
    for contents in [None, Some("not an analysis specification")] {
        if let Some(contents) = contents {
            fs.put(&specification, contents.as_bytes()).unwrap();
        }
        let before = fs.names(directory).unwrap();
        let mut arguments = vec![
            input.clone().into(),
            "-T".into(),
            script.clone().into(),
            "-o".into(),
            output.clone().into(),
        ];
        let original = arguments.clone();
        let mut links = Vec::new();
        // A clock that moves one millisecond each time it is read.
        let ticks = std::sync::atomic::AtomicU64::new(0);
        let clock = || {
            // ORDERING: one thread reads the test's clock.
            std::time::Duration::from_millis(
                ticks.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1,
            )
        };
        let mut laps = oer_build_image_report::steps::Laps::start(&clock);
        let status = link(
            oer_host_os_process::Parent::test_owner(),
            &fs,
            &mut laps,
            &mut arguments,
            strict::InputSections {
                code: &[],
                data: &[],
            },
            Analysis {
                spec: Some(&specification),
                stack_sizes: &[],
            },
            |arguments: &[OsString]| {
                links.push(arguments.to_vec());
                0
            },
        )
        .unwrap();
        assert_eq!(status, 0);
        // One link with the arguments as given, and nothing written.
        assert_eq!(links, std::slice::from_ref(&original));
        assert_eq!(arguments, original);
        assert_eq!(fs.names(directory).unwrap(), before);
        // Its one step is the link.
        assert_eq!(
            laps.steps(),
            [oer_build_image_report::steps::Step {
                name: "the link".into(),
                took: std::time::Duration::from_millis(1),
            }]
        );
    }
}

#[test]
fn a_link_s_steps_are_appended_to_the_file_the_pipeline_made() {
    use oer_build_image_report::steps::Step;
    let fs = Memory::new();
    let file = Path::new("/out/runtime-link-steps.jsonl");
    let step = |name: &str, millis| Step {
        name: name.into(),
        took: std::time::Duration::from_millis(millis),
    };
    // No file made: refused, and none is made.
    assert!(super::write_steps(&fs, file, vec![step("the link", 1)]).is_err());
    assert_eq!(fs.kind(file).unwrap(), None);
    fs.put(file, b"").unwrap();
    super::write_steps(&fs, file, vec![step("the first link", 2)]).unwrap();
    super::write_steps(&fs, file, vec![step("the link", 3)]).unwrap();
    let lines: Vec<Step> = String::from_utf8(fs.read(file).unwrap())
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines, [step("the first link", 2), step("the link", 3)]);
}

#[test]
fn the_analysis_only_first_pass_omits_guards_until_the_bound_is_known() {
    for (chip, expected) in [("esp32s31", vec![0, 1])] {
        let fs = Memory::new();
        let root = Path::new("/repository");
        for (path, text) in oer_build_chip_facts::tracked::FILES {
            fs.put(&root.join(path), text.as_bytes()).unwrap();
        }
        let spec = root.join(strict::SPEC_FILE);
        fs.put(
            &spec,
            toml::to_string(&strict::Spec {
                root: root.to_owned(),
                chip: chip.to_owned(),
                stack_policy: root.join("unused.toml"),
                harts: Vec::new(),
                sections: oer_build_chip_profile::image_sections::ImageSections::default(),
                hot: None,
                installed_traps: Vec::new(),
                stack_reviews: Vec::new(),
            })
            .unwrap()
            .as_bytes(),
        )
        .unwrap();
        let mut arguments = vec![
            OsString::from("-Truntime.x"),
            "-o".into(),
            root.join("runtime.elf").into(),
        ];
        use oer_build_chip_facts::stacks::{
            Stack, Symbol, size_environment, size_variable, symbol,
        };
        let part = root.join(oer_build_chip_render::parts::LINK);
        let status = link(
            oer_host_os_process::Parent::test_owner(),
            &fs,
            &mut oer_build_image_report::steps::Laps::start(&std::time::Duration::default),
            &mut arguments,
            strict::InputSections {
                code: &[],
                data: &[],
            },
            Analysis {
                spec: Some(&spec),
                stack_sizes: &[(size_environment(1, Stack::Main), "4096".to_owned())],
            },
            |arguments: &[OsString]| {
                // The link's part is in the linker's search path, and no
                // value is a `--defsym`.
                assert!(arguments.iter().all(|argument| {
                    !argument
                        .to_str()
                        .is_some_and(|text| text.contains("--defsym"))
                }));
                let text = String::from_utf8(fs.read(&part).unwrap()).unwrap();
                let lines: Vec<&str> = text.lines().collect();
                for hart in &expected {
                    for stack in Stack::ALL {
                        let guard = format!("{} = 0;", symbol(hart, Symbol::GuardBytes(stack)));
                        assert!(lines.contains(&guard.as_str()), "{guard}\n{text}");
                    }
                }
                // The image's allocation of hart 1, and the interrupt stack
                // that follows it.
                let task = format!("{} = 0x1000;", size_variable(1, Stack::Main));
                assert!(lines.contains(&task.as_str()), "{text}");
                assert!(!text.contains(&format!("{} = 0;", size_variable(1, Stack::Isr))));
                assert!(!text.contains("sized_from_bound"), "{text}");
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
        let fs = Memory::new();
        let root = Path::new("/repository");
        for (path, text) in oer_build_chip_facts::tracked::FILES {
            fs.put(&root.join(path), text.as_bytes()).unwrap();
        }
        let spec = root.join(strict::SPEC_FILE);
        fs.put(
            &spec,
            toml::to_string(&strict::Spec {
                root: root.to_owned(),
                chip: chip.to_owned(),
                stack_policy: root.join("unused.toml"),
                harts: Vec::new(),
                sections: oer_build_chip_profile::image_sections::ImageSections::default(),
                hot: hot.map(|level| hot::Level::try_from(level).unwrap()),
                installed_traps: Vec::new(),
                stack_reviews: Vec::new(),
            })
            .unwrap()
            .as_bytes(),
        )
        .unwrap();
        let mut arguments = vec![
            OsString::from("-Truntime.x"),
            "-o".into(),
            root.join("runtime.elf").into(),
        ];
        let part = root.join(oer_build_chip_render::parts::IMAGE);
        let status = link(
            oer_host_os_process::Parent::test_owner(),
            &fs,
            &mut oer_build_image_report::steps::Laps::start(&std::time::Duration::default),
            &mut arguments,
            strict::InputSections {
                code: &[],
                data: &[],
            },
            Analysis {
                spec: Some(&spec),
                stack_sizes: &[],
            },
            |_: &[OsString]| {
                // The image's part is in the linker's search path before the
                // first pass: the levels the image takes, and no other.
                let text = String::from_utf8(fs.read(&part).unwrap()).unwrap();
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
fn folding_and_merging_in_response_files_fail_before_lld_runs() {
    use crate::codegen::CodegenPrecondition;
    let fs = Memory::new();
    let response = Path::new("/link/nested.rsp");
    fs.put(Path::new("/link/outer.rsp"), b"@/link/nested.rsp")
        .unwrap();
    for flag in [
        "--icf=all",
        "--icf none",
        "--lto-newpm-passes=module(mergefunc)",
    ] {
        fs.put(response, flag.as_bytes()).unwrap();
        let mut arguments = expand_response_files(&fs, vec!["@/link/outer.rsp".into()]).unwrap();
        let error = link(
            oer_host_os_process::Parent::test_owner(),
            &fs,
            &mut oer_build_image_report::steps::Laps::start(&std::time::Duration::default),
            &mut arguments,
            strict::InputSections {
                code: &[],
                data: &[],
            },
            Analysis {
                spec: None,
                stack_sizes: &[],
            },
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
            oer_host_os_process::Parent::test_owner(),
            &Memory::new(),
            &mut oer_build_image_report::steps::Laps::start(&std::time::Duration::default),
            &mut arguments,
            strict::InputSections {
                code: &[],
                data: &[],
            },
            Analysis {
                spec: None,
                stack_sizes: &[],
            },
            |actual: &[OsString]| {
                assert_eq!(actual, ["--gc-sections", "-oimage.elf"]);
                0
            }
        )
        .unwrap(),
        0
    );
}

#[test]
fn a_linked_executable_given_as_a_link_input_is_refused_by_name() {
    // An image's link takes objects and archives of them: the rustc link
    // line of `hil-aes` names its LTO object and `compiler_builtins`.
    let mut image = object_declaring(Some(HARTS));
    image[16..18].copy_from_slice(&2u16.to_le_bytes());
    refused(
        inspected("image.elf", &image),
        "image.elf",
        "a linked executable",
    );
    // As an archive's member it is no object of the archive.
    refused(
        inspected("libimage.a", &archive(&[("image.elf", &image)])),
        "libimage.a(image.elf)",
        "no relocatable object",
    );
}

#[test]
fn an_input_section_holds_its_symbols_at_their_offsets() {
    let mut object = WriteObject::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let data = object.add_section(Vec::new(), b".data.pair".to_vec(), SectionKind::Data);
    object.append_section_data(data, &[1; 12], 4);
    for (name, value, size) in [(&b"FIRST"[..], 0, 4), (&b"SECOND"[..], 8, 4)] {
        object.add_symbol(Symbol {
            name: name.to_vec(),
            value,
            size,
            kind: SymbolKind::Data,
            scope: SymbolScope::Linkage,
            weak: false,
            section: SymbolSection::Section(data),
            flags: SymbolFlags::None,
        });
    }
    declare(&mut object, HARTS);
    let fs = Memory::new();
    let path = Path::new("/link/pair.o");
    fs.put(path, &object.write().unwrap()).unwrap();
    let inspection = inspect_inputs(&fs, &[OsString::from(path)], &zeroed(), harts()).unwrap();
    let section = inspection
        .data
        .iter()
        .find(|section| section.name == ".data.pair")
        .expect("the data section");
    let symbols: Vec<_> = section
        .symbols
        .iter()
        .map(|symbol| (symbol.name.as_str(), symbol.offset, symbol.size))
        .collect();
    assert_eq!(
        symbols,
        [
            ("FIRST", Offset::new(0), Offset::new(4)),
            ("SECOND", Offset::new(8), Offset::new(4))
        ]
    );
}
