use super::*;
use crate::exclusion::tests::lease;
use crate::{BootFiles, around};

fn repository() -> tempfile::TempDir {
    crate::tests::repository()
}

/// Every chip whose profile names a flash map for its images.
fn chips(root: &Path) -> Vec<oer_tools_chip_profile::Profile> {
    let chips = oer_tools_chip_profile::Profile::all(root)
        .unwrap()
        .into_iter()
        .filter(|profile| profile.facts.flash.is_some())
        .collect::<Vec<_>>();
    assert!(!chips.is_empty());
    chips
}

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
    // espflash reads the partition table from a path alone (a test of
    // the host's files until it takes the table's bytes).
    let host = &oer_tools_os_durable::Host;
    let repository = repository();
    let root = repository.path();
    for profile in chips(root) {
        let flash = profile.facts.flash.clone().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let application = directory.path().join("app.bin");
        std::fs::write(&application, b"application").unwrap();
        let elf_path = directory.path().join("bootstrap.elf");
        std::fs::write(&elf_path, elf()).unwrap();
        let output = directory.path().join("bundle");
        let bundle = around(
            host,
            lease(&output),
            root,
            &profile,
            &application,
            BootFiles::Encode {
                elf: &elf_path,
                build: crate::tests::package_build(),
            },
        )
        .unwrap();
        // The ROM reads the bootloader in the flash map's bootloader mode,
        // and it ends at its digest.
        let bootloader = std::fs::read(bundle.bootloader()).unwrap();
        assert_eq!(encode::rom_bootloader(&bootloader).unwrap(), bootloader);
        assert_eq!(bootloader[2], mode_byte(flash.bootloader_mode));
        let csv = root.join(&bundle.flash.partitions);
        assert_eq!(
            std::fs::read(bundle.partitions()).unwrap(),
            encode::partition_table(host, &csv).unwrap()
        );
        assert_eq!(
            std::fs::read(bundle.otadata().unwrap()).unwrap(),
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
            oer_tools_image_bundle::ImageBundle::load(host, &output).unwrap(),
            bundle
        );
        // Boot files that are not the chip's are refused.
        assert!(
            around(
                host,
                lease(&directory.path().join("other")),
                root,
                &profile,
                &application,
                BootFiles::Given {
                    bootloader: &application,
                    partition_table: &application,
                },
            )
            .is_err()
        );
        // The chip's own boot files are taken as given, for the ESP-IDF
        // bootloader.
        let given = around(
            host,
            lease(&directory.path().join("given")),
            root,
            &profile,
            &application,
            BootFiles::Given {
                bootloader: &bundle.bootloader(),
                partition_table: &bundle.partitions(),
            },
        )
        .unwrap();
        assert_eq!(given.boot, crate::Boot::EspIdfBootloader);
        assert_eq!(std::fs::read(given.bootloader()).unwrap(), bootloader);
        // A valid bootloader with something else as its partition table is
        // refused too.
        assert!(
            around(
                host,
                lease(&directory.path().join("half")),
                root,
                &profile,
                &application,
                BootFiles::Given {
                    bootloader: &bundle.bootloader(),
                    partition_table: &application,
                },
            )
            .is_err()
        );
    }
}

#[test]
fn the_application_and_the_bootloader_are_encoded_in_the_flash_maps_modes() {
    let repository = repository();
    let root = repository.path();
    for profile in chips(root) {
        let flash = profile.facts.flash.clone().unwrap();
        let csv = root.join(&flash.partitions);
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

/// A compiler result for the real staged orchestrator, with no subprocess or
/// global compiler override. The mandatory audit must reject its flash code
/// before consulting any optional gate, encoding, or publishing the bundle.
#[test]
fn build_refuses_a_cached_bootstrap_even_with_no_or_reported_gates() {
    use crate::sizes::{Provenance, Summary};
    use std::collections::BTreeMap;

    for checks in [
        None,
        Some(crate::Gates {
            enforced: crate::Enforced::Reported,
            ..crate::Gates::all(oer_tools_image_checks::interrupts::Required::Diagnostic)
        }),
    ] {
        let repository = repository();
        let root = repository.path();
        let profile = oer_tools_chip_profile::Profile::load(root, "esp32s31").unwrap();
        let spec = ImageSpec {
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
        };
        let mut cached = elf();
        // The existing RV32 fixture's ET_EXEC header and `.text` address.
        cached[16..18].copy_from_slice(&2_u16.to_le_bytes());
        let address = profile.facts.memory.as_ref().unwrap().flash_xip.origin();
        cached[24..28].copy_from_slice(&address.to_le_bytes());
        let section_headers = u32::from_le_bytes(cached[32..36].try_into().unwrap()) as usize;
        let text_address = section_headers + 40 + 12;
        cached[text_address..text_address + 4].copy_from_slice(&address.to_le_bytes());
        // The stack policy and the placement audit read the host's files
        // (`StackPolicy::load`, `placement::bootstrap`).
        let error = build(
            oer_tools_os_process::Parent::test_owner(),
            &oer_tools_os_durable::Host,
            lease(&spec.output),
            &spec,
            &profile,
            Declared {
                instrumentation: &Instrumentation::default(),
                task_stack: crate::task_stack::TaskStackChoices::default(),
                critical_section_hart: profile.facts.interrupts.as_ref().unwrap().boot_hart,
                harts: &[profile.facts.interrupts.as_ref().unwrap().boot_hart],
                irq_stacks: &crate::irq_stack::IrqStackChoices::default(),
                panics: &oer_tools_image_checks::panics::Contract::default(),
                hot: None,
            },
            |input, _bundle| {
                let bootstrap_elf = input.output.join(files::BOOTSTRAP_ELF);
                std::fs::write(&bootstrap_elf, &cached)?;
                Ok(Compiled {
                    bootstrap_elf,
                    runtime_elf: input.output.join(files::RUNTIME_ELF),
                    runtime_crc32: 0,
                    values: crate::large_values::Report::new(input.policy.max_move_bytes),
                    sizes: Summary {
                        schema: crate::sizes::SCHEMA,
                        type_min_bytes: 0,
                        provenance: Provenance {
                            commit: String::new(),
                            dirty: false,
                            rustc: String::new(),
                            chip: spec.chip.clone(),
                            package: "fixture".into(),
                            binary: "fixture".into(),
                            target: profile.facts.rust_target.clone(),
                            profile: crate::FIRMWARE_PROFILE.into(),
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
                        },
                        elfs: BTreeMap::new(),
                        image_files: BTreeMap::new(),
                        embedded_payloads: vec![],
                    },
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
        assert!(
            !spec.output.exists(),
            "an invalid bundle must not be published"
        );
        let staging = oer_tools_image_bundle::staging_directory(&spec.output).unwrap();
        assert!(
            !staging.join(files::APPLICATION).exists(),
            "audit precedes encoding"
        );
        assert!(!staging.join(oer_tools_image_bundle::MANIFEST).exists());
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

/// What the library's bundled loader decides is the boot file alone: a
/// bootstrap linked through the shared script encodes to the application
/// image held here, whichever loader the library bundles. The boot file is
/// that loader under the flash map's header, so the test holds its header
/// and its length, not its bytes.
#[test]
fn a_linked_bootstrap_encodes_to_the_held_application_image_and_boot_file_header() {
    use sha2::{Digest as _, Sha256};
    // The linked bootstrap is committed input (`fixtures/README.md`);
    // espflash reads the partition table from a path alone (a test of the
    // host's files until it takes the table's bytes).
    let host = &oer_tools_os_durable::Host;
    let repository = repository();
    let root = repository.path();
    let profile = oer_tools_chip_profile::Profile::tracked("esp32s31").unwrap();
    let directory = tempfile::tempdir().unwrap();
    let elf = include_bytes!("fixtures/bootstrap-loader.elf");
    let mut bundle = ImageBundle::new(
        directory.path(),
        &profile,
        profile.facts.flash.clone().unwrap(),
        crate::tests::package_build(),
    );
    let (application, _) = encode_application(host, root, &profile, elf, &bundle).unwrap();
    let digest = Sha256::digest(&application)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    assert_eq!(
        digest,
        "8f34bdbfe5d4b93d8ed523ef2800ff363b3bce9802a49580e22957c577b1f37c"
    );
    encode_boot_files(host, root, &profile, elf, &mut bundle).unwrap();
    let boot = std::fs::read(bundle.bootloader()).unwrap();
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
