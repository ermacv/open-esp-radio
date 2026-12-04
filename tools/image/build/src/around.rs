//! Bundles made around an application encoded earlier.

use std::path::Path;

use oer_tools_chip_profile::Profile;
use oer_tools_image_bundle::ImageBundle;
use oer_tools_os_durable::FileSystem;

use crate::{
    Boot, Result,
    exclusion::{Hold, Lease, Staging},
};

/// The boot files of a bundle made around an application encoded before.
pub enum BootFiles<'a> {
    /// A staged image: the bootloader is encoded from an ELF of the
    /// application (its bytes do not depend on the ELF's code), the
    /// partition table from the chip's CSV, and the OTA selection beside them;
    /// `build` is what the archived application was built with.
    Encode {
        elf: &'a Path,
        build: oer_tools_image_bundle::Build,
    },
    /// A catalog image the ESP-IDF bootloader loads: the bootloader and
    /// partition table of its own build ([`Boot::EspIdfBootloader`]).
    Given {
        bootloader: &'a Path,
        partition_table: &'a Path,
    },
}

/// The bundle published in the output `lease` holds (built in its staging
/// directory, see [`crate::exclusion::Staging`]) in `fs` of an
/// `application` image encoded earlier (a run's archive, or a catalog
/// ESP-IDF build) for the chip of `profile` in the repository at `root`,
/// with the boot files `boot` names: what a replay or a catalog application
/// flashes, encoded here so a flash still only writes bundle files.
pub fn around<H: Hold>(
    fs: &dyn FileSystem,
    lease: Lease<H>,
    root: &Path,
    profile: &Profile,
    application: &Path,
    boot: BootFiles<'_>,
) -> Result<ImageBundle> {
    let flash = profile
        .facts
        .flash
        .clone()
        .ok_or("the chip names no flash map")?;
    match boot {
        BootFiles::Encode { elf, build } => {
            let staging = Staging::begin(fs, lease)?;
            let mut bundle = ImageBundle::new(staging.directory(), profile, flash, build);
            fs.copy(application, &bundle.application())?;
            crate::staged::encode_boot_files(fs, root, profile, &fs.read(elf)?, &mut bundle)?;
            staging.publish(fs, bundle)
        }
        BootFiles::Given {
            bootloader,
            partition_table,
        } => esp_idf(
            fs,
            lease,
            &EspIdfChip {
                id: &profile.facts.id,
                rust_target: &profile.facts.rust_target,
                espflash_chip: &profile.facts.espflash_chip,
                flash: &flash,
            },
            application,
            bootloader,
            partition_table,
        ),
    }
}

/// A chip as the boot files of a catalog ESP-IDF build need it: the chip's
/// identity for the bundle and its flash map.
pub struct EspIdfChip<'a> {
    pub id: &'a str,
    pub rust_target: &'a str,
    /// The chip as `espflash` names it.
    pub espflash_chip: &'a str,
    pub flash: &'a oer_chips_family_facts::FlashMap,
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
    // before anything is staged.
    let espflash = crate::encode::chip(chip.espflash_chip)?;
    let read = |path: &Path| {
        fs.read(path)
            .map_err(|error| format!("{}: {error}", path.display()))
    };
    crate::encode::require_chip_image(&read(bootloader)?, espflash)
        .map_err(|error| format!("bootloader {}: {error}", bootloader.display()))?;
    crate::encode::require_partition_table(&read(partition_table)?)
        .map_err(|error| format!("partition table {}: {error}", partition_table.display()))?;
    let staging = Staging::begin(fs, lease)?;
    let bundle = ImageBundle::from_parts(
        staging.directory(),
        chip.id,
        chip.rust_target,
        Boot::EspIdfBootloader,
        chip.flash.clone(),
        oer_tools_image_bundle::Build::EspIdf,
    );
    fs.copy(application, &bundle.application())?;
    fs.copy(bootloader, &bundle.bootloader())?;
    fs.copy(partition_table, &bundle.partitions())?;
    staging.publish(fs, bundle)
}

#[cfg(test)]
mod tests;
