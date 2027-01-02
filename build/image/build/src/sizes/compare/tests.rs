use super::*;
use oer_build_image_report::memory::{
    Hole, Measurements, Memory as Storage, Section, SectionClass, StackBound, TYPE_MIN_BYTES,
};
use oer_build_image_report::{Analyzed, EmbeddedPayload, Provenance, Sizes};
use oer_host_os_files::Memory;

fn summary() -> Report {
    Report {
        analysis: Analyzed::default(),
        steps: Vec::new(),
        provenance: Provenance {
            commit: "base".into(),
            dirty: false,
            rustc: "rustc fixture".into(),
            chip: "test".into(),
            package: "image".into(),
            binary: "image".into(),
            target: "rv32".into(),
            profile: "firmware".into(),
            profile_settings: "opt-level=3".into(),
            features: vec![],
            default_features: false,
            instrumentation: Vec::new(),
            purpose: oer_build_image_bundle::Purpose::Analysis,
            layout_seed: None,
            configuration_sha256: BTreeMap::new(),
            stack_policy: "stack.toml".into(),
            stack_policy_sources: BTreeMap::new(),
            flags: BTreeMap::new(),
        },
        memory: Sizes {
            type_min_bytes: TYPE_MIN_BYTES,
            image_files: BTreeMap::new(),
            embedded_payloads: Vec::new(),
            elfs: BTreeMap::from([(
                "runtime".into(),
                Measurements {
                    sections: BTreeMap::from([
                        (
                            ".text".into(),
                            Section {
                                memory: Storage::Flash,
                                class: SectionClass::Code,
                                filler: vec![],
                                nobits: false,
                                executable: true,
                                writable: false,
                                address: 0x40000000,
                                bytes: 4096,
                            },
                        ),
                        (".data".into(), ram(100)),
                        (".bss".into(), ram(200)),
                    ]),
                    allocated_stacks: BTreeMap::from([("boot".into(), 8192)]),
                    types: BTreeMap::from([("fixture::Large<u32>".into(), 256)]),
                    frames: BTreeMap::from([("fixture::poll<u32>".into(), vec![256])]),
                    bounds: BTreeMap::from([(
                        "boot".into(),
                        StackBound {
                            root: "main".into(),
                            bytes: 2048,
                            complete: false,
                            holes: BTreeSet::from([hole("old")]),
                            maximum_frame: 256,
                        },
                    )]),
                    ..Measurements::default()
                },
            )]),
        },
    }
}
/// Write `report` into `directory` in `fs` as a build publishes it, the
/// image files there measured.
fn publish(mut report: Report, fs: &Memory, directory: &Path) {
    super::super::contents(&mut report.memory, fs, directory).unwrap();
    crate::write_over(
        fs,
        &directory.join(super::super::FILE),
        &report.to_bytes().unwrap(),
    )
    .unwrap();
}

fn ram(bytes: u64) -> Section {
    Section {
        memory: Storage::Sram,
        class: SectionClass::Writable,
        filler: vec![],
        nobits: false,
        executable: false,
        writable: true,
        address: 0x20000000,
        bytes,
    }
}
fn hole(name: &str) -> Hole {
    Hole {
        function: name.into(),
        offset: Some(8),
        inline_chain: vec![],
        reason: "register call".into(),
    }
}
fn runtime(summary: &mut Report) -> &mut Measurements {
    summary.memory.elfs.get_mut("runtime").unwrap()
}

#[test]
fn identical_sizes_ignore_commit_dirt_and_resource_use() {
    let a = summary();
    let mut b = a.clone();
    b.provenance.commit = "head".into();
    b.provenance.dirty = true;
    runtime(&mut b).resources.work_units = 999;
    assert_eq!(compare(&a, &b).unwrap().0, Verdict::Same);
}
#[test]
fn type_frame_and_bound_growth_is_reported_never_stopped() {
    for growth in [64, 65, 4096] {
        for kind in ["type", "frame", "bound", "root maximum frame"] {
            let a = summary();
            let mut b = a.clone();
            let m = runtime(&mut b);
            match kind {
                "type" => *m.types.values_mut().next().unwrap() += growth,
                "frame" => m.frames.values_mut().next().unwrap()[0] += growth,
                "bound" => m.bounds.get_mut("boot").unwrap().bytes += growth,
                _ => m.bounds.get_mut("boot").unwrap().maximum_frame += growth,
            }
            assert_eq!(
                compare(&a, &b).unwrap().0,
                Verdict::Report,
                "{kind} {growth}"
            );
        }
    }
}
#[test]
fn code_growth_is_reported_never_stopped() {
    for growth in [1024, 1025, 2048] {
        let a = summary();
        let mut b = a.clone();
        runtime(&mut b).sections.get_mut(".text").unwrap().bytes += growth;
        assert_eq!(compare(&a, &b).unwrap().0, Verdict::Report, "{growth}");
    }
}
#[test]
fn sram_section_and_allocated_stack_growth_is_reported_never_stopped() {
    let a = summary();
    let mut b = a.clone();
    let m = runtime(&mut b);
    m.sections.get_mut(".data").unwrap().bytes += 4;
    m.sections.get_mut(".bss").unwrap().bytes -= 100;
    assert_eq!(compare(&a, &b).unwrap().0, Verdict::Report);
    for (bytes, expected) in [(8191, Verdict::Report), (8193, Verdict::Report)] {
        let mut b = a.clone();
        runtime(&mut b)
            .allocated_stacks
            .insert("boot".into(), bytes);
        let (verdict, _, shown) = compare(&a, &b).unwrap();
        assert_eq!(verdict, expected);
        assert_eq!(
            shown.contains("GROWTH: ") && shown.contains("allocated stack `boot`"),
            bytes > 8192
        );
    }
    let mut b = a.clone();
    runtime(&mut b).sections.get_mut(".data").unwrap().bytes += 4;
    let (verdict, _, shown) = compare(&a, &b).unwrap();
    assert_eq!(verdict, Verdict::Report);
    assert!(shown.contains("GROWTH: ") && shown.contains("section `.data` +4 B"));
}
#[test]
fn a_new_hole_is_reported_and_an_equal_count_cannot_hide_a_different_one() {
    let a = summary();
    let mut b = a.clone();
    runtime(&mut b).bounds.get_mut("boot").unwrap().holes = BTreeSet::from([hole("new")]);
    let (verdict, _, shown) = compare(&a, &b).unwrap();
    assert_eq!(verdict, Verdict::Report);
    assert!(shown.contains("new hole: new+0x8"));
}
#[test]
fn incompatible_origins_are_errors() {
    let a = summary();
    for field in [
        "image",
        "target",
        "profile",
        "config",
        "compiler",
        "features",
        "default-features",
        "instrumentation",
        "flags",
    ] {
        let mut b = a.clone();
        match field {
            "image" => b.provenance.binary = "other".into(),
            "target" => b.provenance.target = "other".into(),
            "profile" => b.provenance.profile = "other".into(),
            "config" => {
                b.provenance
                    .configuration_sha256
                    .insert("country".into(), Some("different".into()));
            }
            "compiler" => b.provenance.rustc = "other".into(),
            "features" => b.provenance.features.push("different".into()),
            "default-features" => b.provenance.default_features = !b.provenance.default_features,
            "instrumentation" => b.provenance.instrumentation.push("trace".into()),
            _ => {
                b.provenance.flags.insert(
                    "runtime".into(),
                    BTreeMap::from([("RUSTFLAGS".into(), "different".into())]),
                );
            }
        }
        assert!(compare(&a, &b).is_err(), "{field}");
    }
}
#[test]
fn new_and_removed_functions_and_types_are_named_even_at_zero_size() {
    let a = summary();
    let mut b = a.clone();
    let m = runtime(&mut b);
    m.types.clear();
    m.types.insert("fixture::New<u8>".into(), 256);
    m.frames.clear();
    m.frames.insert("fixture::new<u8>".into(), vec![0]);
    let (verdict, _, shown) = compare(&a, &b).unwrap();
    assert_eq!(verdict, Verdict::Report);
    for line in [
        "new type (runtime): `fixture::New<u8>`",
        "removed type (runtime): `fixture::Large<u32>`",
        "new function (runtime): `fixture::new<u8>`",
        "removed function (runtime): `fixture::poll<u32>`",
    ] {
        assert!(shown.contains(line), "{shown}");
    }
}
#[test]
fn code_growth_is_accumulated_across_elfs_and_sections() {
    let a = summary();
    let mut b = a.clone();
    let mut second = a.memory.elfs["runtime"].clone();
    second.sections.get_mut(".text").unwrap().bytes += 600;
    let mut a = a;
    a.memory
        .elfs
        .insert("bootstrap".into(), a.memory.elfs["runtime"].clone());
    b.memory.elfs.insert("bootstrap".into(), second);
    runtime(&mut b).sections.get_mut(".text").unwrap().bytes += 600;
    assert_eq!(compare(&a, &b).unwrap().0, Verdict::Report);
}
#[test]
fn directory_comparison_is_read_only_and_reports_every_image() {
    let fs = Memory::new();
    let base = Path::new("/sizes/base");
    let head = Path::new("/sizes/head");
    for root in [base, head] {
        let image = root.join("nested/image");
        oer_host_os_files::create_directories(
            &fs,
            &image,
            oer_host_os_files::jsonl::Durability::Cached,
        )
        .unwrap();
        publish(summary(), &fs, &image);
        // A hidden directory is not searched.
        fs.put(&root.join(".hidden/report.json"), b"not read")
            .unwrap();
    }
    let before = fs.names(Path::new("/sizes/head/nested/image")).unwrap();
    let result = compare_directories(&fs, base, head).unwrap();
    assert_eq!(result.verdict, Verdict::Same);
    assert!(result.output.contains("overall: same"));
    assert_eq!(
        fs.names(Path::new("/sizes/head/nested/image")).unwrap(),
        before
    );
    assert!(compare_directories(&fs, base, Path::new("/sizes/missing")).is_err());
    // An image directory whose bundle has no summary is refused.
    fs.put(
        &head.join("other").join(oer_build_image_bundle::MANIFEST),
        b"{}",
    )
    .unwrap();
    let error = compare_directories(&fs, base, head)
        .unwrap_err()
        .to_string();
    assert!(error.contains("missing report.json"), "{error}");
}

#[test]
fn stack_allocation_flags_are_reported_by_the_allocation_rule() {
    let mut a = summary();
    a.provenance.flags.insert(
        "runtime".into(),
        BTreeMap::from([
            ("RUSTFLAGS".into(), "same compiler flags".into()),
            (
                format!("OPEN_RADIO_ISR_STACK_HART{}_BYTES", 0),
                "8192".into(),
            ),
        ]),
    );
    let mut b = a.clone();
    b.provenance.flags.get_mut("runtime").unwrap().insert(
        format!("OPEN_RADIO_ISR_STACK_HART{}_BYTES", 0),
        "16384".into(),
    );
    runtime(&mut b)
        .allocated_stacks
        .insert("boot".into(), 16384);
    assert_eq!(compare(&a, &b).unwrap().0, Verdict::Report);
}

fn psram_contents(bytes: u64, executable: bool) -> Section {
    Section {
        memory: Storage::Psram,
        class: if executable {
            SectionClass::Code
        } else {
            SectionClass::ReadOnly
        },
        filler: vec![],
        nobits: false,
        executable,
        writable: false,
        address: 0x5000_0000,
        bytes,
    }
}

#[test]
fn linker_padding_growth_cancels_no_code_or_ram_budget() {
    let mut a = summary();
    runtime(&mut a).sections.insert(
        "arbitrary-tail".into(),
        Section {
            class: SectionClass::Filler,
            ..psram_contents(1024, false)
        },
    );
    let mut b = a.clone();
    runtime(&mut b).sections.get_mut(".text").unwrap().bytes -= 466;
    runtime(&mut b)
        .sections
        .get_mut("arbitrary-tail")
        .unwrap()
        .bytes += 688;
    a.memory.image_files.insert("runtime.bin".into(), 65536);
    b.memory.image_files.insert("runtime.bin".into(), 65536);
    let (verdict, code, shown) = compare(&a, &b).unwrap();
    assert_eq!(verdict, Verdict::Report);
    assert_eq!(code, -466);
    assert!(shown.contains("| runtime.bin | 65536 | 65536 | +0 |"));
}

#[test]
fn psram_code_and_read_only_data_share_the_net_code_budget() {
    for executable in [true, false] {
        for (growth, expected) in [
            (652, Verdict::Report),
            (1024, Verdict::Report),
            (1025, Verdict::Report),
        ] {
            let mut a = summary();
            runtime(&mut a)
                .sections
                .insert("contents".into(), psram_contents(2048, executable));
            let mut b = a.clone();
            runtime(&mut b).sections.get_mut("contents").unwrap().bytes += growth;
            let (verdict, code, shown) = compare(&a, &b).unwrap();
            assert_eq!(verdict, expected);
            assert_eq!(code, i128::from(growth));
            assert!(!shown.contains("section `contents` grows"), "{shown}");
        }
    }
    let a = summary();
    let mut b = a.clone();
    runtime(&mut b).sections.get_mut(".text").unwrap().bytes -= 700;
    runtime(&mut b)
        .sections
        .insert(".rodata".into(), psram_contents(800, false));
    assert_eq!(compare(&a, &b).unwrap().1, 100);
}

#[test]
fn executable_and_read_only_sram_are_also_ram() {
    for executable in [true, false] {
        let mut a = summary();
        let mut s = psram_contents(64, executable);
        s.memory = Storage::Sram;
        runtime(&mut a)
            .sections
            .insert(".critical.rodata".into(), s);
        let mut b = a.clone();
        runtime(&mut b)
            .sections
            .get_mut(".critical.rodata")
            .unwrap()
            .bytes += 4;
        let (verdict, _, shown) = compare(&a, &b).unwrap();
        assert_eq!(verdict, Verdict::Report);
        assert!(shown.contains("section `.critical.rodata` +4 B"));
    }
}

#[test]
fn moving_code_to_sram_has_zero_net_code_and_the_ram_growth_is_reported() {
    let mut a = summary();
    runtime(&mut a).sections.get_mut(".text").unwrap().memory = Storage::Psram;
    let mut b = a.clone();
    runtime(&mut b).sections.get_mut(".text").unwrap().bytes -= 512;
    let mut strict = psram_contents(512, true);
    strict.memory = Storage::Sram;
    runtime(&mut b)
        .sections
        .insert(".strict.text".into(), strict);
    let (verdict, code, shown) = compare(&a, &b).unwrap();
    assert_eq!((verdict, code), (Verdict::Report, 0));
    assert!(shown.contains("section `.strict.text` +512 B"));
    assert!(!shown.contains("code growth"));
}

#[test]
fn source_hole_identity_ignores_offsets_but_retains_chain_and_multiplicity() {
    let a = summary();
    let mut b = a.clone();
    let moved = Hole {
        offset: Some(900),
        ..hole("old")
    };
    runtime(&mut b).bounds.get_mut("boot").unwrap().holes = BTreeSet::from([moved.clone()]);
    assert!(!compare(&a, &b).unwrap().2.contains("new hole:"));
    let mut changed = b.clone();
    let h = Hole {
        inline_chain: vec!["other::inline".into()],
        ..moved.clone()
    };
    runtime(&mut changed).bounds.get_mut("boot").unwrap().holes = BTreeSet::from([h]);
    assert_eq!(compare(&a, &changed).unwrap().0, Verdict::Report);
    runtime(&mut b)
        .bounds
        .get_mut("boot")
        .unwrap()
        .holes
        .insert(Hole {
            offset: Some(1000),
            ..moved
        });
    let (verdict, _, shown) = compare(&a, &b).unwrap();
    assert_eq!(verdict, Verdict::Report);
    assert_eq!(shown.matches("new hole:").count(), 1);
}

#[test]
fn embedded_runtime_is_counted_once_and_own_bootstrap_code_is_counted() {
    let mut a = summary();
    a.memory.elfs.insert(
        "bootstrap".into(),
        Measurements {
            sections: BTreeMap::from([
                (".text".into(), psram_contents(100, true)),
                (".rodata".into(), psram_contents(2048, false)),
            ]),
            ..Measurements::default()
        },
    );
    a.memory.embedded_payloads.push(EmbeddedPayload {
        source_file: "runtime.bin".into(),
        elf: "bootstrap".into(),
        section: ".rodata".into(),
        address: 0x5000_0000,
        bytes: 2048,
        sha256: "fixture".into(),
    });
    let mut b = a.clone();
    runtime(&mut b).sections.get_mut(".text").unwrap().bytes += 700;
    b.memory
        .elfs
        .get_mut("bootstrap")
        .unwrap()
        .sections
        .get_mut(".rodata")
        .unwrap()
        .bytes += 700;
    b.memory.embedded_payloads[0].bytes += 700;
    assert_eq!(
        (compare(&a, &b).unwrap().0, compare(&a, &b).unwrap().1),
        (Verdict::Report, 700)
    );
    let mut b = a.clone();
    b.memory
        .elfs
        .get_mut("bootstrap")
        .unwrap()
        .sections
        .get_mut(".text")
        .unwrap()
        .bytes += 1025;
    assert_eq!(
        (compare(&a, &b).unwrap().0, compare(&a, &b).unwrap().1),
        (Verdict::Report, 1025)
    );
}

#[test]
fn a_record_of_another_form_is_an_error() {
    let fs = Memory::new();
    let directory = Path::new("/image");
    fs.put(&directory.join(super::super::FILE), br#"{"another":0}"#)
        .unwrap();
    assert!(
        Report::read(&fs, directory)
            .unwrap_err()
            .to_string()
            .contains("build the image again")
    );
}

#[test]
fn a_current_summary_without_its_instrumentation_is_refused() {
    let mut value = serde_json::to_value(summary()).unwrap();
    value["provenance"]
        .as_object_mut()
        .unwrap()
        .remove("instrumentation");
    let fs = Memory::new();
    let directory = Path::new("/image");
    fs.put(
        &directory.join(super::super::FILE),
        &serde_json::to_vec(&value).unwrap(),
    )
    .unwrap();
    let error = Report::read(&fs, directory).unwrap_err().to_string();
    assert!(error.contains("missing field `instrumentation`"), "{error}");
}

#[test]
fn embedded_copy_is_identified_by_bytes_not_section_name() {
    use object::{Architecture, BinaryFormat, Endianness, SectionKind, write::Object};
    let fs = Memory::new();
    let directory = Path::new("/image");
    let payload = b"a unique runtime payload with a checksum";
    fs.put(&directory.join("runtime.bin"), payload).unwrap();
    fs.put(&directory.join("application.bin"), b"application")
        .unwrap();
    let mut writer = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let section = writer.add_section(
        vec![],
        b".arbitrary.placement".to_vec(),
        SectionKind::ReadOnlyData,
    );
    writer.append_section_data(section, &[0; 17], 1);
    writer.append_section_data(section, payload, 1);
    let mut bytes = writer.write().unwrap();
    // A link of it at zero: a static executable.
    bytes[16..18].copy_from_slice(&2u16.to_le_bytes());
    fs.put(&directory.join("bootstrap.elf"), &bytes).unwrap();
    let mut s = summary();
    super::super::contents(&mut s.memory, &fs, directory).unwrap();
    assert_eq!(s.memory.embedded_payloads.len(), 1);
    let embedded = &s.memory.embedded_payloads[0];
    assert_eq!(embedded.section, ".arbitrary.placement");
    assert_eq!(
        (embedded.address, embedded.bytes),
        (17, payload.len() as u64)
    );
    assert_eq!(embedded.sha256, oer_host_os_files::sha256_bytes(payload));
    assert_eq!(s.memory.image_files["application.bin"], 11);
    fs.put(&directory.join("runtime.bin"), b"not the embedded runtime")
        .unwrap();
    assert!(
        super::super::contents(&mut s.memory, &fs, directory)
            .unwrap_err()
            .to_string()
            .contains("no byte-identical copy")
    );
}

#[test]
fn embedded_runtime_alignment_is_not_own_bootstrap_code() {
    let mut a = summary();
    let mut rodata = psram_contents(4096, false);
    rodata.filler.push(oer_build_image_report::memory::Filler {
        address: rodata.address + 2048,
        bytes: 2048,
        contract: "payload alignment".into(),
    });
    a.memory.elfs.insert(
        "bootstrap".into(),
        Measurements {
            sections: BTreeMap::from([(".rodata".into(), rodata)]),
            ..Measurements::default()
        },
    );
    a.memory.embedded_payloads.push(EmbeddedPayload {
        source_file: "runtime.bin".into(),
        elf: "bootstrap".into(),
        section: ".rodata".into(),
        address: 0x5000_0000,
        bytes: 2048,
        sha256: "fixture".into(),
    });
    let mut b = a.clone();
    runtime(&mut b).sections.get_mut(".text").unwrap().bytes += 700;
    b.memory.embedded_payloads[0].bytes += 700;
    let filler = &mut b
        .memory
        .elfs
        .get_mut("bootstrap")
        .unwrap()
        .sections
        .get_mut(".rodata")
        .unwrap()
        .filler[0];
    filler.address += 700;
    filler.bytes -= 700;
    assert_eq!(
        (compare(&a, &b).unwrap().0, compare(&a, &b).unwrap().1),
        (Verdict::Report, 700)
    );
}

#[test]
fn an_interrupt_stack_grows_only_as_an_allocated_stack() {
    let mut a = summary();
    runtime(&mut a)
        .allocated_stacks
        .insert("irq hart 0".into(), 4096);
    let mut b = a.clone();
    runtime(&mut b)
        .allocated_stacks
        .insert("irq hart 0".into(), 4112);
    assert_eq!(compare(&a, &b).unwrap().0, Verdict::Report);
    runtime(&mut b)
        .allocated_stacks
        .insert("irq hart 0".into(), 4080);
    assert_eq!(compare(&a, &b).unwrap().0, Verdict::Report);
}

#[test]
fn writable_psram_growth_is_reported_and_so_is_sram_growth() {
    let mut a = summary();
    let psram = Section {
        writable: true,
        class: SectionClass::Writable,
        ..psram_contents(4096, false)
    };
    runtime(&mut a).sections.insert("psram-data".into(), psram);
    let mut b = a.clone();
    runtime(&mut b)
        .sections
        .get_mut("psram-data")
        .unwrap()
        .bytes += 4096;
    assert_eq!(compare(&a, &b).unwrap().0, Verdict::Report);
    let mut c = a.clone();
    runtime(&mut c).sections.get_mut(".data").unwrap().bytes += 4;
    assert_eq!(compare(&a, &c).unwrap().0, Verdict::Report);
}

#[test]
fn a_composition_uses_the_sum_without_weakening_same_image_provenance() {
    let a = summary();
    let mut b = a.clone();
    b.provenance.package = "system".into();
    b.provenance.features.push("system".into());
    let mut head = a.clone();
    head.provenance.package = "station-agent".into();
    runtime(&mut head).sections.get_mut(".data").unwrap().bytes = 200;
    runtime(&mut head).sections.get_mut(".bss").unwrap().bytes = 400;
    runtime(&mut head)
        .allocated_stacks
        .insert("boot".into(), 16384);
    assert!(compare(&a, &head).is_err());
    assert_eq!(
        composition(&[a.clone(), b.clone()], &head).unwrap().verdict,
        Verdict::Report
    );
    *runtime(&mut head).allocated_stacks.get_mut("boot").unwrap() += 1;
    assert_eq!(
        composition(&[a.clone(), b.clone()], &head).unwrap().verdict,
        Verdict::Report
    );
    *runtime(&mut head).allocated_stacks.get_mut("boot").unwrap() -= 1;
    runtime(&mut head).sections.get_mut(".bss").unwrap().bytes += 1;
    assert_eq!(
        composition(&[a.clone(), b.clone()], &head).unwrap().verdict,
        Verdict::Report
    );
    head.provenance.rustc = "different compiler".into();
    assert!(composition(&[a, b], &head).is_err());
}

#[test]
fn empty_composition_placeholders_do_not_change_storage_class_or_budget() {
    let a = summary();
    let mut b = a.clone();
    let placeholder = runtime(&mut b).sections.get_mut(".data").unwrap();
    placeholder.bytes = 0;
    placeholder.memory = Storage::Psram;
    placeholder.class = SectionClass::ReadOnly;
    let head = a.clone();
    assert_eq!(
        composition(&[a.clone(), b.clone()], &head).unwrap().verdict,
        Verdict::Report
    );
    let mut larger = head;
    runtime(&mut larger)
        .sections
        .get_mut(".data")
        .unwrap()
        .bytes += 1;
    assert_eq!(
        composition(&[a, b], &larger).unwrap().verdict,
        Verdict::Report
    );
}

#[test]
fn an_unused_interrupt_stack_is_an_allocation_difference_not_an_incompatible_build() {
    let mut a = summary();
    a.provenance.flags.insert(
        "runtime".into(),
        BTreeMap::from([("RUSTFLAGS".into(), "same compiler flags".into())]),
    );
    let mut b = a.clone();
    b.provenance
        .flags
        .get_mut("runtime")
        .unwrap()
        .insert(format!("OPEN_RADIO_ISR_STACK_HART{}_BYTES", 3), "0".into());
    runtime(&mut a)
        .allocated_stacks
        .insert("hart1_irq".into(), 2144);
    runtime(&mut b)
        .allocated_stacks
        .insert("hart1_irq".into(), 0);
    assert!(compare(&a, &b).is_ok());
}

#[test]
fn an_entry_removed_during_the_walk_is_absent_and_any_other_failure_is_kept() {
    use oer_host_os_files::{Errno, Fault, Operation};
    let fs = Memory::new();
    let root = Path::new("/sizes/head");
    let image = root.join("nested/image");
    oer_host_os_files::create_directories(
        &fs,
        &image,
        oer_host_os_files::jsonl::Durability::Cached,
    )
    .unwrap();
    publish(summary(), &fs, &image);
    // Listed after `nested`: an image directory another job removes.
    oer_host_os_files::create_directories(
        &fs,
        &root.join("vanished"),
        oer_host_os_files::jsonl::Durability::Cached,
    )
    .unwrap();
    // `nested` and `nested/image` are looked at; `vanished` is gone by then.
    fs.fail_after(Operation::SymlinkMetadata, 2, Fault::Refuse(Errno::NOENT));
    assert_eq!(summaries(&fs, root).unwrap().len(), 1);
    fs.fail_after(Operation::SymlinkMetadata, 2, Fault::Refuse(Errno::ACCESS));
    let error = summaries(&fs, root).unwrap_err().to_string();
    assert!(error.contains("denied"), "{error}");
}

/// The record of a runtime whose task passes the copy of 36 octets at `site`,
/// on `line`, `passes` times, and whose generic function has two instances of
/// `bytes` octets together.
fn analysed(site: u32, line: &str, passes: u64, bytes: u64) -> Report {
    use oer_build_image_report::{
        Part,
        copies::{Code, Copies, CopyPath, CopySite, Pass, Repeated},
        generics::Generics,
    };
    let mut report = summary();
    let generics = Generics::of([
        ("net::poll::<u8>", bytes / 2),
        ("net::poll::<u16>", bytes - bytes / 2),
    ]);
    report.analysis.parts = vec![
        Part::Copies {
            copies: Copies {
                entries: Vec::new(),
                roots: None,
                limit: 512,
                sites: vec![CopySite {
                    site,
                    returns: None,
                    entry: "memcpy".into(),
                    caller: Code {
                        name: "net::Open<net::Port>::keeps".into(),
                        address: site,
                        size: 8,
                    },
                    bytes: Some(36),
                    source: vec![line.into()],
                    roots: Vec::new(),
                    repeated: Repeated::No,
                }],
                paths: vec![CopyPath {
                    root: "T1".into(),
                    passes: vec![Pass { site, passes }],
                }],
            },
        },
        Part::Generics { generics },
    ];
    report
}

#[test]
fn a_copy_of_a_longest_path_and_a_generic_function_are_compared_wherever_they_lie() {
    let compared = |base: &Report, head: &Report| compare(base, head).unwrap();
    // As a build publishes it and the command reads it.
    let read = |report: &Report| Report::from_bytes(&report.to_bytes().unwrap()).unwrap();
    let base = read(&analysed(0x1000, "net/open.rs:12", 43, 900));
    // The same code at another address and line is the same.
    let (verdict, _, text) = compared(&base, &analysed(0x2000, "net/open.rs:40", 43, 900));
    assert_eq!(verdict, Verdict::Same, "{text}");
    let (verdict, code, text) = compared(&base, &analysed(0x2000, "net/open.rs:40", 3, 700));
    assert_eq!((verdict, code), (Verdict::Report, 0));
    for row in [
        "| runtime | passes of a copy on the longest path | `T1: 36 bytes in net::Open::keeps at net/open.rs` | 43 | 3 | -40 |",
        "| runtime | generic function, bytes | `net::poll` | 900 | 700 | -200 |",
    ] {
        assert!(text.contains(row), "{row}\n{text}");
    }
    assert!(!text.contains("generic function, instances"), "{text}");
}
