//! Bundles made around an application encoded earlier: a catalog ESP-IDF
//! build's, with the boot files of its own build.

use std::path::Path;

use oer_tools_image_bundle::ImageBundle;
use oer_tools_os_durable::FileSystem;

use crate::{
    Boot, Result,
    exclusion::{Building, Hold, Lease},
};

/// A chip as the boot files of a catalog ESP-IDF build need it: the chip's
/// identity for the bundle and its flash map.
pub struct EspIdfChip<'a> {
    pub id: &'a str,
    pub rust_target: &'a str,
    /// The chip as `espflash` names it.
    pub espflash_chip: &'a str,
    pub flash: &'a oer_tools_chip_facts::FlashMap,
}

/// The bundle published in the output `lease` holds, in `fs`, of a catalog
/// `application` with the bootloader and partition table of its own
/// ESP-IDF build ([`Boot::EspIdfBootloader`]).
pub fn esp_idf<H: Hold>(
    fs: &dyn FileSystem,
    lease: Lease<H>,
    chip: &EspIdfChip<'_>,
    application: &Path,
    bootloader: &Path,
    partition_table: &Path,
) -> Result<ImageBundle> {
    // Given boot files are another build's: refuse what is not the chip's
    // before the output is emptied. Every input is read before then: any
    // may lie in it.
    let espflash = crate::encode::chip(chip.espflash_chip)?;
    let read = |path: &Path| {
        fs.read(path)
            .map_err(|error| format!("{}: {error}", path.display()))
    };
    let bootloader_bytes = read(bootloader)?;
    crate::encode::require_chip_image(&bootloader_bytes, espflash)
        .map_err(|error| format!("bootloader {}: {error}", bootloader.display()))?;
    let partition_bytes = read(partition_table)?;
    crate::encode::require_partition_table(&partition_bytes)
        .map_err(|error| format!("partition table {}: {error}", partition_table.display()))?;
    let application = read(application)?;
    let building = Building::begin(fs, lease)?;
    let bundle = ImageBundle::from_parts(
        building.directory(),
        chip.id,
        chip.rust_target,
        Boot::EspIdfBootloader,
        oer_tools_image_bundle::FlashOffsets::of(chip.flash),
        oer_tools_image_bundle::Build::EspIdf,
    );
    crate::write_over(fs, &bundle.application(), &application)?;
    crate::write_over(fs, &bundle.bootloader(), &bootloader_bytes)?;
    crate::write_over(fs, &bundle.partitions(), &partition_bytes)?;
    building.publish(fs, bundle)
}

#[cfg(test)]
pub(crate) mod tests;
