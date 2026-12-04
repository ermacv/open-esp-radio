use super::*;
use crate::exclusion::tests::lease;
use crate::tests::{ROOT, flash_profiles, partition_tables};
use oer_chips_family_facts::Boot;
use oer_tools_chip_profile::Profile;
use oer_tools_os_durable::{Errno, Fault, Memory, Operation};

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

/// The bundle published in `output` in `fs` of `application` with the boot
/// files `bootloader` and `partition_table` of a catalog build for the chip
/// of `profile`.
pub(crate) fn given(
    fs: &Memory,
    output: &Path,
    profile: &Profile,
    application: &Path,
    bootloader: &Path,
    partition_table: &Path,
) -> Result<ImageBundle> {
    let flash = profile.facts.flash.clone().unwrap();
    esp_idf(
        fs,
        lease(output),
        &EspIdfChip {
            id: &profile.facts.id,
            rust_target: &profile.facts.rust_target,
            espflash_chip: &profile.facts.espflash_chip,
            flash: &flash,
        },
        application,
        bootloader,
        partition_table,
    )
}

#[test]
fn boot_files_of_another_chip_or_no_boot_files_are_refused() {
    let fs = tree();
    let application = file(&fs, "app.bin", b"application");
    let (mut bootloader, table) = boot_files(&fs);
    bootloader[12] ^= 0x40;
    let foreign = file(&fs, "foreign.bin", &bootloader);
    let table = file(&fs, "table.bin", &table);
    let output = Path::new("/work/bundle");
    let error = given(&fs, output, &profile(), &application, &foreign, &table)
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
    let application = file(&fs, "app.bin", b"application");
    let (bootloader_bytes, table_bytes) = boot_files(&fs);
    let bootloader = file(&fs, "bootloader.bin", &bootloader_bytes);
    let table = file(&fs, "partition-table.bin", &table_bytes);
    let output = Path::new("/work/bundle");
    let bundle = given(&fs, output, &profile(), &application, &bootloader, &table).unwrap();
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
}

#[test]
fn a_failed_rebuild_leaves_no_bundle_and_the_next_build_writes_it_again() {
    let fs = tree();
    let application = file(&fs, "app.bin", b"application");
    let (bootloader_bytes, table_bytes) = boot_files(&fs);
    let bootloader = file(&fs, "bootloader.bin", &bootloader_bytes);
    let table = file(&fs, "table.bin", &table_bytes);
    let output = Path::new("/work/bundle");
    let published = given(&fs, output, &profile(), &application, &bootloader, &table).unwrap();
    // The rebuild writes its new application, then the disk fills while it
    // writes the bootloader.
    let replacement = file(&fs, "new.bin", b"replacement");
    fs.fail_after(
        Operation::Write,
        1,
        Fault::Short {
            written: 3,
            error: Errno::NOSPC,
        },
    );
    assert!(given(&fs, output, &profile(), &replacement, &bootloader, &table).is_err());
    fs.heal();
    // The output holds the failed build's application and no manifest: no
    // bundle loads from it.
    assert!(ImageBundle::load(&fs, output).is_err());
    assert_eq!(fs.read(&published.application()).unwrap(), b"replacement");
    // The next build writes it again.
    let rebuilt = given(&fs, output, &profile(), &application, &bootloader, &table).unwrap();
    assert_eq!(ImageBundle::load(&fs, output).unwrap(), rebuilt);
    assert_eq!(rebuilt, published);
}

#[test]
fn inputs_that_lie_in_the_output_are_read_before_it_is_emptied() {
    let fs = tree();
    let (bootloader_bytes, table_bytes) = boot_files(&fs);
    // A rebuild from the files of the bundle it replaces.
    let output = Path::new("/work/bundle");
    let application = output.join("app.bin");
    let bootloader = output.join("bootloader.bin");
    let table = output.join("partition-table.bin");
    fs.put(&application, b"application").unwrap();
    fs.put(&bootloader, &bootloader_bytes).unwrap();
    fs.put(&table, &table_bytes).unwrap();
    let bundle = given(&fs, output, &profile(), &application, &bootloader, &table).unwrap();
    assert_eq!(
        bundle
            .segments()
            .iter()
            .map(|segment| fs.read(&segment.file).unwrap())
            .collect::<Vec<_>>(),
        [bootloader_bytes, table_bytes, b"application".to_vec()]
    );
    assert_eq!(ImageBundle::load(&fs, output).unwrap(), bundle);
}
