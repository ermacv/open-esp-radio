use super::*;
use crate::exclusion::tests::lease;
use crate::tests::{ROOT, flash_profiles, partition_tables};
use oer_tools_os_durable::Memory;

/// The first tracked chip with images; a catalog image of it boots through
/// its own ESP-IDF bootloader.
fn profile() -> Profile {
    flash_profiles().remove(0)
}

/// Boot files of [`profile`]'s chip as a catalog build gives them: an ESP
/// image header of the chip standing in for its bootloader, and the binary
/// form of the chip's partition table in `fs`.
fn boot_files(fs: &Memory) -> (Vec<u8>, Vec<u8>) {
    let profile = profile();
    let chip = crate::encode::chip(&profile.facts.espflash_chip).unwrap();
    let mut bootloader = vec![0; 24];
    bootloader[0] = 0xe9;
    bootloader[1] = 1;
    bootloader[12..14].copy_from_slice(&chip.id().to_le_bytes());
    let table = crate::encode::partition_table(
        fs,
        &Path::new(ROOT).join(profile.facts.flash.unwrap().partitions),
    )
    .unwrap();
    (bootloader, table)
}

/// The repository and a directory `/work` for the test's files, which
/// `file` places there.
fn tree() -> Memory {
    partition_tables()
}

fn file(fs: &Memory, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let path = Path::new("/work").join(name);
    fs.put(&path, bytes).unwrap();
    path
}

#[test]
fn boot_files_of_another_chip_or_no_boot_files_are_refused() {
    let fs = tree();
    let root = Path::new(ROOT);
    let application = file(&fs, "app.bin", b"application");
    let (mut bootloader, table) = boot_files(&fs);
    bootloader[12] ^= 0x40;
    let foreign = file(&fs, "foreign.bin", &bootloader);
    let table = file(&fs, "table.bin", &table);
    let output = Path::new("/work/bundle");
    let error = around(
        &fs,
        lease(output),
        root,
        &profile(),
        &application,
        BootFiles::Given {
            bootloader: &foreign,
            partition_table: &table,
        },
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("chip id"), "{error}");
    // Nothing was staged or published.
    assert_eq!(fs.kind(output).unwrap(), None);
    assert_eq!(fs.names(Path::new("/work")).unwrap().len(), 3);
}

#[test]
fn an_esp_idf_bundle_takes_its_catalog_boot_files_and_has_no_ota_selection() {
    let fs = tree();
    let root = Path::new(ROOT);
    let application = file(&fs, "app.bin", b"application");
    let (bootloader_bytes, table_bytes) = boot_files(&fs);
    let bootloader = file(&fs, "bootloader.bin", &bootloader_bytes);
    let table = file(&fs, "partition-table.bin", &table_bytes);
    let output = Path::new("/work/bundle");
    let bundle = around(
        &fs,
        lease(output),
        root,
        &profile(),
        &application,
        BootFiles::Given {
            bootloader: &bootloader,
            partition_table: &table,
        },
    )
    .unwrap();
    assert_eq!(bundle.boot, Boot::EspIdfBootloader);
    assert_eq!(bundle.otadata(), None);
    let segments = bundle.segments();
    assert_eq!(
        segments
            .iter()
            .map(|segment| (segment.offset, fs.read(&segment.file).unwrap()))
            .collect::<Vec<_>>(),
        [
            (0x2000, bootloader_bytes),
            (0x8000, table_bytes),
            (0x1_0000, b"application".to_vec()),
        ]
    );
    // A loaded bundle is the written one; one without its files is refused.
    assert_eq!(ImageBundle::load(&fs, output).unwrap(), bundle);
    fs.remove_file(&bundle.partitions()).unwrap();
    let error = ImageBundle::load(&fs, output).unwrap_err().to_string();
    assert!(error.contains("partition table"), "{error}");
    let elf = file(&fs, "app.elf", b"");
    assert!(
        around(
            &fs,
            lease(Path::new("/work/other")),
            root,
            &profile(),
            &application,
            BootFiles::Encode {
                elf: &elf,
                build: crate::tests::package_build(),
            },
        )
        .is_err()
    );
}

#[test]
fn a_run_flashes_a_copy_holding_exactly_its_archived_application() {
    let fs = tree();
    let root = Path::new(ROOT);
    let application = file(&fs, "app.bin", b"application");
    let (bootloader_bytes, table_bytes) = boot_files(&fs);
    let bootloader = file(&fs, "bootloader.bin", &bootloader_bytes);
    let table = file(&fs, "table.bin", &table_bytes);
    let built = around(
        &fs,
        lease(Path::new("/work/built")),
        root,
        &profile(),
        &application,
        BootFiles::Given {
            bootloader: &bootloader,
            partition_table: &table,
        },
    )
    .unwrap();
    let archived = file(&fs, "archived.bin", b"application");
    let copy = built
        .with_application(&fs, &archived, Path::new("/work/run"))
        .unwrap();
    assert_eq!(fs.read(&copy.application()).unwrap(), b"application");
    assert_eq!(fs.read(&copy.bootloader()).unwrap(), bootloader_bytes);
    assert_eq!(ImageBundle::load(&fs, &copy.directory).unwrap(), copy);
    let other = file(&fs, "other.bin", b"other");
    assert!(
        built
            .with_application(&fs, &other, Path::new("/work/refused"))
            .is_err()
    );
}

#[test]
fn a_failed_rebuild_leaves_no_bundle_and_the_next_build_writes_it_again() {
    let fs = tree();
    let root = Path::new(ROOT);
    let application = file(&fs, "app.bin", b"application");
    let (bootloader_bytes, table_bytes) = boot_files(&fs);
    let bootloader = file(&fs, "bootloader.bin", &bootloader_bytes);
    let table = file(&fs, "table.bin", &table_bytes);
    let output = Path::new("/work/bundle");
    let published = around(
        &fs,
        lease(output),
        root,
        &profile(),
        &application,
        BootFiles::Given {
            bootloader: &bootloader,
            partition_table: &table,
        },
    )
    .unwrap();
    // The rebuild copies its new application, then fails encoding the boot
    // files of an empty ELF.
    let replacement = file(&fs, "new.bin", b"replacement");
    let elf = file(&fs, "app.elf", b"");
    assert!(
        around(
            &fs,
            lease(output),
            root,
            &profile(),
            &replacement,
            BootFiles::Encode {
                elf: &elf,
                build: crate::tests::package_build(),
            },
        )
        .is_err()
    );
    // The output holds the failed build's application and no manifest: no
    // bundle loads from it.
    assert!(ImageBundle::load(&fs, output).is_err());
    assert_eq!(fs.read(&published.application()).unwrap(), b"replacement");
    // The next build writes it again.
    let rebuilt = around(
        &fs,
        lease(output),
        root,
        &profile(),
        &application,
        BootFiles::Given {
            bootloader: &bootloader,
            partition_table: &table,
        },
    )
    .unwrap();
    assert_eq!(ImageBundle::load(&fs, output).unwrap(), rebuilt);
    assert_eq!(rebuilt, published);
}
