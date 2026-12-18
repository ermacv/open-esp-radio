use super::*;
use crate::around::tests::given;
use crate::exclusion::tests::lease;
use oer_tools_os_durable::{FileSystem, Memory};
use std::path::PathBuf;

/// Byte 2 of an ESP image header: its flash mode.
fn mode_byte(mode: oer_chips_family_facts::FlashMode) -> u8 {
    match mode {
        oer_chips_family_facts::FlashMode::Qio => 0,
        oer_chips_family_facts::FlashMode::Qout => 1,
        oer_chips_family_facts::FlashMode::Dio => 2,
        oer_chips_family_facts::FlashMode::Dout => 3,
    }
}

/// A relocatable RV32 ELF whose only content is four bytes of `.text`.
pub(crate) fn elf() -> Vec<u8> {
    let code = [0x13, 0, 0, 0];
    let names = b"\0.text\0.shstrtab\0";
    let text = 52;
    let strings = text + code.len();
    let sections = (strings + names.len()).next_multiple_of(4);
    let mut out = Vec::with_capacity(sections + 120);
    out.extend_from_slice(b"\x7fELF\x01\x01\x01\0\0\0\0\0\0\0\0\0");
    for half in [1u16, 243] {
        out.extend_from_slice(&half.to_le_bytes());
    }
    for word in [1u32, 0, 0, sections as u32, 1] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    for half in [52u16, 0, 0, 40, 3, 2] {
        out.extend_from_slice(&half.to_le_bytes());
    }
    out.extend_from_slice(&code);
    out.extend_from_slice(names);
    out.resize(sections, 0);
    let header = |out: &mut Vec<u8>, fields: [u32; 10]| {
        for field in fields {
            out.extend_from_slice(&field.to_le_bytes());
        }
    };
    header(&mut out, [0; 10]);
    header(
        &mut out,
        [1, 1, 6, 0, text as u32, code.len() as u32, 0, 0, 2, 0],
    );
    header(
        &mut out,
        [7, 3, 0, 0, strings as u32, names.len() as u32, 0, 0, 1, 0],
    );
    out
}

#[test]
fn the_flash_map_is_the_partition_tables() {
    let fs = crate::tests::partition_tables();
    let root = Path::new(crate::tests::ROOT);
    for profile in crate::tests::flash_profiles() {
        let flash = profile.facts.flash.unwrap();
        let table = partitions(&fs, root, &flash).unwrap();
        let application = table
            .iter()
            .find(|partition| partition.application)
            .unwrap();
        assert_eq!(
            (application.name.as_str(), application.offset),
            ("ota_0", flash.application)
        );
        let otadata = table.iter().find(|partition| partition.otadata).unwrap();
        assert_eq!(otadata.offset, flash.otadata);
        assert!(flash.partition_table < otadata.offset);
        assert!(flash.bootloader < flash.partition_table);
    }
}

#[test]
fn the_boot_files_are_encoded_into_the_bundle() {
    let root = Path::new(crate::tests::ROOT);
    for mut profile in crate::tests::flash_profiles() {
        let fs = Memory::new();
        let _table = crate::tests::held_partition_table(&fs, &mut profile);
        let flash = profile.facts.flash.clone().unwrap();
        let directory = Path::new("/work");
        let application = directory.join("app.bin");
        fs.put(&application, b"application").unwrap();
        let output = directory.join("bundle");
        fs.create_dir(&output).unwrap();
        let mut bundle = ImageBundle::new(
            &output,
            &profile,
            flash.clone(),
            crate::tests::package_build(),
        );
        crate::write_over(&fs, &bundle.application(), b"application").unwrap();
        // A bootstrap that is not an ELF is refused, and no bootloader is
        // written.
        assert!(encode_boot_files(&fs, root, &profile, b"", &mut bundle).is_err());
        assert_eq!(fs.kind(&bundle.bootloader()).unwrap(), None);
        encode_boot_files(&fs, root, &profile, &elf(), &mut bundle).unwrap();
        let bundle = bundle.publish(&fs).unwrap();
        // The ROM reads the bootloader in the flash map's bootloader mode,
        // and it ends at its digest.
        let bootloader = fs.read(&bundle.bootloader()).unwrap();
        assert_eq!(encode::rom_bootloader(&bootloader).unwrap(), bootloader);
        assert_eq!(bootloader[2], mode_byte(flash.bootloader_mode));
        let csv = root.join(&bundle.flash.partitions);
        assert_eq!(
            fs.read(&bundle.partitions()).unwrap(),
            encode::partition_table(&fs, &csv).unwrap()
        );
        assert_eq!(
            fs.read(&bundle.otadata().unwrap()).unwrap(),
            encode::ota_selector_image(0)
        );
        let segments = bundle
            .segments()
            .into_iter()
            .map(|segment| (segment.offset, segment.description))
            .collect::<Vec<_>>();
        assert_eq!(
            segments,
            [
                (flash.bootloader, "bootloader"),
                (flash.partition_table, "partition table"),
                (flash.application, "application"),
                (flash.otadata, "OTA selection"),
            ]
        );
        assert_eq!(
            oer_tools_image_bundle::ImageBundle::load(&fs, &output).unwrap(),
            bundle
        );
        // Boot files that are not the chip's are refused.
        assert!(
            given(
                &fs,
                &directory.join("other"),
                &profile,
                &application,
                &application,
                &application
            )
            .is_err()
        );
        // The chip's own boot files are taken as given, for the ESP-IDF
        // bootloader.
        let taken = given(
            &fs,
            &directory.join("given"),
            &profile,
            &application,
            &bundle.bootloader(),
            &bundle.partitions(),
        )
        .unwrap();
        assert_eq!(taken.boot, crate::Boot::EspIdfBootloader);
        assert_eq!(fs.read(&taken.bootloader()).unwrap(), bootloader);
        // A valid bootloader with something else as its partition table is
        // refused too.
        assert!(
            given(
                &fs,
                &directory.join("half"),
                &profile,
                &application,
                &bundle.bootloader(),
                &application
            )
            .is_err()
        );
    }
}

#[test]
fn the_application_and_the_bootloader_are_encoded_in_the_flash_maps_modes() {
    for mut profile in crate::tests::flash_profiles() {
        let _table = crate::tests::held_partition_table(&Memory::new(), &mut profile);
        let flash = profile.facts.flash.clone().unwrap();
        let csv = PathBuf::from(&flash.partitions);
        let chip = encode::chip(&profile.facts.espflash_chip).unwrap();
        let application = encode::encode(
            &elf(),
            chip,
            encode::Encoding::application(&flash, MMU_PAGE_SIZE).unwrap(),
            Some(&csv),
            flash.partition_table,
            Some("ota_0"),
        )
        .unwrap();
        let rom = encode::encode(
            &elf(),
            chip,
            encode::Encoding::bootloader(&flash, MMU_PAGE_SIZE).unwrap(),
            Some(&csv),
            flash.partition_table,
            None,
        )
        .unwrap();
        assert_eq!(
            application.application[2],
            mode_byte(flash.application_encoding.mode)
        );
        assert_eq!(rom.bootloader[2], mode_byte(flash.bootloader_mode));
        assert_eq!(application.partition_table, rom.partition_table);
    }
}

/// An analysis build of the `fixture` package for `profile`'s chip in the
/// repository at [`crate::tests::ROOT`], into its `bundle`, with `checks`.
fn analysis(profile: &oer_tools_chip_profile::Profile, checks: Option<crate::Gates>) -> ImageSpec {
    let root = Path::new(crate::tests::ROOT);
    ImageSpec {
        purpose: oer_tools_image_bundle::Purpose::Analysis,
        root: root.into(),
        chip: profile.facts.id.clone(),
        application: crate::Application {
            package: "fixture".into(),
            binary: "fixture".into(),
            features: vec![],
            default_features: true,
        },
        stack_policy: profile.stack_policy(),
        layout_seed: None,
        runtime_environment: vec![],
        output: root.join("bundle"),
        checks,
        level: crate::Level::Size,
    }
}

/// The staged orchestrator empties its output, so the runtime link the last
/// build left there is read before: a second build whose link Cargo reports
/// Fresh, with nothing changed, restores that record and cleans nothing.
#[test]
fn a_fresh_unchanged_runtime_link_restores_the_last_builds_record_and_cleans_nothing() {
    use oer_tools_image_checks::linker::strict::{FRAGMENTS, Fingerprint, PLACEMENT, Placement};
    let fs = crate::tests::memory_repository();
    let root = Path::new(crate::tests::ROOT);
    let profile = oer_tools_chip_profile::Profile::load(&fs, root, "esp32s31").unwrap();
    let spec = analysis(&profile, None);
    // The ELF, the linker and the specification the last link read,
    // unchanged since.
    let work = Path::new("/work");
    let (elf, linker, specification) = (
        work.join("runtime.elf"),
        work.join("linker"),
        work.join("spec.toml"),
    );
    for path in [&elf, &linker, &specification] {
        fs.put(path, b"unchanged").unwrap();
    }
    let digest = oer_tools_os_durable::sha256_bytes(b"unchanged");
    let placement = Placement {
        fingerprint: Some(Fingerprint {
            elf_sha256: digest.clone(),
            linker_sha256: digest.clone(),
            inputs: [(specification.clone(), digest)].into(),
        }),
        ..Placement::default()
    };
    let record = toml::to_string(&placement).unwrap();
    let fragments = placement.fragments();
    // The last build's bundle holds its record and fragment.
    fs.put(&spec.output.join(PLACEMENT), record.as_bytes())
        .unwrap();
    for (fragment, text) in FRAGMENTS.into_iter().zip(&fragments) {
        fs.put(&spec.output.join(fragment), text.as_bytes())
            .unwrap();
    }
    let builds = std::cell::RefCell::new(Vec::new());
    let error = build(
        oer_tools_os_process::Parent::test_owner(),
        super::Environment {
            fs: &fs,
            clock: &std::time::Duration::default,
        },
        lease(&spec.output),
        &spec,
        &profile,
        Declared {
            instrumentation: &Instrumentation::default(),
            critical_section_hart: profile.facts.interrupts.as_ref().unwrap().boot_hart,
            harts: &[profile.facts.interrupts.as_ref().unwrap().boot_hart],
            stacks: &crate::stacks::StackChoices::default(),
            installed: &[],
            panics: &oer_tools_image_checks::panics::Contract::default(),
            hot: None,
        },
        |input, _bundle| {
            // Cargo reports the link Fresh: no linker runs, the emptied
            // output holds no record.
            crate::strict::build_reusing(
                &fs,
                |invalidate| {
                    builds.borrow_mut().push(invalidate);
                    Ok(())
                },
                input.output,
                input.previous_link,
                &elf,
                &specification,
                &linker,
            )?;
            Err("the test ends after the runtime link".into())
        },
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("the test ends"), "{error}");
    // One build, never invalidated, and the record and fragment are the
    // output's again.
    assert_eq!(builds.into_inner(), [false]);
    assert_eq!(
        fs.read(&spec.output.join(PLACEMENT)).unwrap(),
        record.as_bytes()
    );
    for (fragment, text) in FRAGMENTS.into_iter().zip(&fragments) {
        assert_eq!(
            fs.read(&spec.output.join(fragment)).unwrap(),
            text.as_bytes()
        );
    }
}

/// A compiler result for the real staged orchestrator, with no subprocess or
/// global compiler override. The mandatory audit must reject its flash code
/// before consulting any optional gate, encoding, or publishing the bundle.
#[test]
fn build_refuses_a_cached_bootstrap_even_with_no_or_reported_gates() {
    use oer_tools_image_report::Provenance;
    use std::collections::BTreeMap;

    for checks in [
        None,
        Some(crate::Gates {
            enforced: crate::Enforced::Reported,
            ..crate::Gates::all(oer_tools_image_checks::interrupts::Required::Diagnostic)
        }),
    ] {
        let fs = crate::tests::memory_repository();
        let root = Path::new(crate::tests::ROOT);
        let profile = oer_tools_chip_profile::Profile::load(&fs, root, "esp32s31").unwrap();
        let spec = analysis(&profile, checks);
        let mut cached = elf();
        // The existing RV32 fixture's ET_EXEC header and `.text` address.
        cached[16..18].copy_from_slice(&2_u16.to_le_bytes());
        let address = profile.facts.memory.as_ref().unwrap().flash_xip.origin();
        cached[24..28].copy_from_slice(&address.to_le_bytes());
        let section_headers = u32::from_le_bytes(cached[32..36].try_into().unwrap()) as usize;
        let text_address = section_headers + 40 + 12;
        cached[text_address..text_address + 4].copy_from_slice(&address.to_le_bytes());
        let error = build(
            oer_tools_os_process::Parent::test_owner(),
            super::Environment {
                fs: &fs,
                clock: &std::time::Duration::default,
            },
            lease(&spec.output),
            &spec,
            &profile,
            Declared {
                instrumentation: &Instrumentation::default(),
                critical_section_hart: profile.facts.interrupts.as_ref().unwrap().boot_hart,
                harts: &[profile.facts.interrupts.as_ref().unwrap().boot_hart],
                stacks: &crate::stacks::StackChoices::default(),
                installed: &[],
                panics: &oer_tools_image_checks::panics::Contract::default(),
                hot: None,
            },
            |input, _bundle| {
                let bootstrap_elf = input.output.join(files::BOOTSTRAP_ELF);
                fs.create_new(&bootstrap_elf, oer_tools_os_durable::NEW_FILE_MODE)?
                    .write_all(&cached)?;
                Ok(Compiled {
                    bootstrap_elf,
                    runtime_elf: input.output.join(files::RUNTIME_ELF),
                    runtime_crc32: 0,
                    values: crate::large_values::Report::new(input.policy.max_move_bytes),
                    sizes: crate::sizes::record_of(Provenance {
                        commit: String::new(),
                        dirty: false,
                        rustc: String::new(),
                        chip: spec.chip.clone(),
                        package: "fixture".into(),
                        binary: "fixture".into(),
                        target: profile.facts.rust_target.clone(),
                        profile: crate::Level::Size.profile().into(),
                        profile_settings: String::new(),
                        features: vec![],
                        default_features: true,
                        instrumentation: Vec::new(),
                        purpose: spec.purpose,
                        layout_seed: None,
                        configuration_sha256: BTreeMap::new(),
                        stack_policy: String::new(),
                        stack_policy_sources: BTreeMap::new(),
                        flags: BTreeMap::new(),
                    }),
                })
            },
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("bootstrap cache-off placement failed"),
            "{error}"
        );
        assert!(error.contains(".text"), "{error}");
        // An invalid bundle has no manifest: it does not load.
        assert!(oer_tools_image_bundle::ImageBundle::load(&fs, &spec.output).is_err());
        let output = &spec.output;
        assert_eq!(
            fs.kind(&output.join(files::APPLICATION)).unwrap(),
            None,
            "audit precedes encoding"
        );
        assert_eq!(
            fs.kind(&output.join(oer_tools_image_bundle::MANIFEST))
                .unwrap(),
            None
        );
        // The log names the step that failed.
        let log = fs.read(&output.join(files::BUILD_LOG)).unwrap();
        assert!(
            String::from_utf8(log)
                .unwrap()
                .contains("==> bootstrap cache-off placement"),
        );
    }
}

#[test]
fn the_loader_count_gate_rejects_one_and_three_mappings_without_executable_code() {
    let profile = oer_tools_chip_profile::Profile::tracked("esp32s31").unwrap();
    let flash = profile.facts.memory.as_ref().unwrap().flash_xip;
    assert!(audit_loader_mappings(&profile, &[]).is_err());
    assert!(audit_loader_mappings(&profile, &[0; 24]).is_err());
    for count in [1_u8, 2, 3] {
        let mut image = vec![0; 24];
        image[0] = 0xe9;
        image[1] = count;
        for index in 0..count {
            image.extend((flash.origin() + u32::from(index) * 16).to_le_bytes());
            image.extend(4_u32.to_le_bytes());
            image.extend([0; 4]);
        }
        assert_eq!(audit_loader_mappings(&profile, &image).is_ok(), count == 2);
        image.pop();
        assert!(audit_loader_mappings(&profile, &image).is_err());
    }
}

/// The vendor's second stage reads the application descriptor: the
/// pipeline's encoder of the application refuses a bootstrap without one,
/// naming the image, and encodes the same bootstrap with it.
#[test]
fn a_bootstrap_without_the_application_descriptor_is_refused_before_encoding() {
    let fs = Memory::new();
    let root = Path::new(crate::tests::ROOT);
    let mut profile = oer_tools_chip_profile::Profile::tracked("esp32s31").unwrap();
    let _table = crate::tests::held_partition_table(&fs, &mut profile);
    let elf = include_bytes!("fixtures/bootstrap-loader.elf");
    fs.create_dir(Path::new("/bundle")).unwrap();
    let bundle = ImageBundle::new(
        Path::new("/bundle"),
        &profile,
        profile.facts.flash.clone().unwrap(),
        crate::tests::package_build(),
    );
    assert!(encode_application(&fs, root, &profile, elf, &bundle).is_ok());
    // The same ELF with its descriptor's section renamed (one byte of the
    // section-name table): no `esp_app_desc` symbol is in it either.
    let name = b".flash.appdesc";
    let at = elf
        .windows(name.len())
        .position(|window| window == name)
        .unwrap();
    let mut without = elf.to_vec();
    without[at + name.len() - 1] = b'x';
    let error = encode_application(&fs, root, &profile, &without, &bundle)
        .unwrap_err()
        .to_string();
    assert!(error.contains("/bundle"), "{error}");
    assert!(error.contains("esp_app_desc"), "{error}");
}

/// What the library's bundled loader decides is the boot file alone: a
/// bootstrap linked through the shared script encodes to the application
/// image held here, whichever loader the library bundles. The boot file is
/// that loader under the flash map's header, so the test holds its header
/// and its length, not its bytes.
#[test]
fn a_linked_bootstrap_encodes_to_the_held_application_image_and_boot_file_header() {
    use sha2::{Digest as _, Sha256};
    // The linked bootstrap is committed input (`fixtures/README.md`).
    let fs = Memory::new();
    let root = Path::new(crate::tests::ROOT);
    let mut profile = oer_tools_chip_profile::Profile::tracked("esp32s31").unwrap();
    let _table = crate::tests::held_partition_table(&fs, &mut profile);
    let elf = include_bytes!("fixtures/bootstrap-loader.elf");
    fs.create_dir(Path::new("/bundle")).unwrap();
    let mut bundle = ImageBundle::new(
        Path::new("/bundle"),
        &profile,
        profile.facts.flash.clone().unwrap(),
        crate::tests::package_build(),
    );
    let (application, _) = encode_application(&fs, root, &profile, elf, &bundle).unwrap();
    let digest = Sha256::digest(&application)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    assert_eq!(
        digest,
        "e9b972cc4d9b26665ab0d9c4b300dff0033334d55397968ec9319833e6e7713c"
    );
    encode_boot_files(&fs, root, &profile, elf, &mut bundle).unwrap();
    let boot = fs.read(&bundle.bootloader()).unwrap();
    assert_eq!(boot.len(), 20832);
    // Magic, three segments, DIO, the flash map's size and clock (16 MiB,
    // 80 MHz), the entry, the WP pin, the drive settings, the chip id, the
    // minimum and maximum revisions, the reserved bytes and the digest flag.
    assert_eq!(
        boot[..24],
        [
            0xe9, 3, 2, 0x4f, 0xba, 0xa2, 0x06, 0x2f, 0xee, 0, 0, 0, 0x20, 0, 0, 0, 0, 0x63, 0, 0,
            0, 0, 0, 1
        ]
    );
}

#[test]
fn a_stage_s_link_steps_are_read_under_its_name() {
    use oer_tools_image_report::steps::Step;
    let fs = Memory::new();
    let file = Path::new("/out").join(super::link_steps_file("runtime"));
    fs.put(
        &file,
        b"{\"name\":\"the first link\",\"took\":{\"secs\":1,\"nanos\":5}}\n\
          {\"name\":\"the analysis after the first link\",\"took\":{\"secs\":0,\"nanos\":7}}\n",
    )
    .unwrap();
    assert_eq!(
        super::link_steps(&fs, &file, "runtime").unwrap(),
        [
            Step {
                name: "runtime link: the first link".into(),
                took: std::time::Duration::new(1, 5),
            },
            Step {
                name: "runtime link: the analysis after the first link".into(),
                took: std::time::Duration::from_nanos(7),
            },
        ]
    );
    // No link ran (cargo found it fresh): no step.
    fs.put(&file, b"").unwrap();
    assert_eq!(super::link_steps(&fs, &file, "runtime").unwrap(), []);
    // A line that is no step is refused.
    fs.put(&file, b"the link\n").unwrap();
    assert!(super::link_steps(&fs, &file, "runtime").is_err());
}
