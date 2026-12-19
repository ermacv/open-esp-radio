//! The boot chain of an image's chip as its three owners state it: the ROM
//! as the first-stage loader (the chip's facts, [`RomBoot`]), the vendor
//! SDK's second-stage bootloader ([`SecondStage`]) and its partition table
//! ([`PartitionTable`]), both `oer-tools-vendor-boot-chain`'s. No type here
//! joins them: the pipeline reads each where it lies and records in the
//! bundle where each file goes ([`placement`]).

use std::{collections::BTreeMap, path::Path};

use oer_tools_chip_facts::{Facts, RomBoot};
use oer_tools_image_bundle::Content;
use oer_tools_os_durable::{FileSystem, inputs::Inputs};
use oer_tools_vendor_boot_chain::{
    partitions::{self, PartitionTable},
    second_stage::{self, SecondStage},
};

use crate::Result;

/// The boot facts of the ROM of `facts`' chip.
pub fn rom(facts: &Facts) -> Result<&RomBoot> {
    Ok(&facts
        .rom
        .as_ref()
        .ok_or_else(|| format!("{} names no ROM, so no first-stage loader", facts.id))?
        .boot)
}

/// The flash of `facts`' module, in MiB.
pub fn flash_mib(facts: &Facts) -> Result<u32> {
    Ok(facts
        .module
        .as_ref()
        .ok_or_else(|| format!("{} names no module, so no flash", facts.id))?
        .flash
        .size_mib)
}

/// The MMU page that maps flash and PSRAM (`[staged] mmu-page-bytes`): an
/// encoded segment's mapped address and its file offset agree modulo it.
pub fn mmu_page_bytes(facts: &Facts) -> Result<u32> {
    Ok(facts
        .staged
        .as_ref()
        .ok_or_else(|| format!("{} has no `[staged]`, so no MMU page", facts.id))?
        .mmu_page_bytes)
}

/// The second stage of `chip` in the tree at `root` in `fs`.
pub fn second_stage(fs: &dyn FileSystem, root: &Path, chip: &str) -> Result<SecondStage> {
    let mut inputs = Inputs::default();
    Ok(second_stage::read(&mut tree(fs, root, &mut inputs), chip)?)
}

/// The partition table of `chip` in the tree at `root` in `fs`, on a flash
/// of `flash_mib` MiB.
pub fn partitions(
    fs: &dyn FileSystem,
    root: &Path,
    chip: &str,
    flash_mib: u32,
) -> Result<PartitionTable> {
    let mut inputs = Inputs::default();
    Ok(partitions::read(
        &mut tree(fs, root, &mut inputs),
        chip,
        u64::from(flash_mib) << 20,
    )?)
}

fn tree<'a>(
    fs: &'a dyn FileSystem,
    root: &'a Path,
    inputs: &'a mut Inputs,
) -> oer_tools_chip_profile::Tree<'a> {
    oer_tools_chip_profile::Tree { fs, root, inputs }
}

/// Where a bundle's boot files and application go: the first image where
/// the ROM reads it, the partition table where the second stage reads it,
/// and the application at the table's application partition.
pub fn placement(
    rom: &RomBoot,
    stage: &SecondStage,
    table: &PartitionTable,
) -> BTreeMap<Content, u32> {
    BTreeMap::from([
        (Content::Bootloader, rom.first_image),
        (Content::PartitionTable, stage.partition_table),
        (Content::Application, table.application().offset),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_file_lies_where_its_owner_reads_it() {
        let facts = oer_tools_chip_profile::Profile::tracked("esp32s31")
            .unwrap()
            .facts;
        let (stage, _) = oer_tools_vendor_boot_chain::tracked::second_stage("esp32s31").unwrap();
        let table = PartitionTable::of(
            "applications.csv",
            "nvs, data, nvs, 0x9000, 0x4000\notadata, data, ota, 0xd000, 0x2000\n\
             ota_0, app, ota_0, 0x20000, 0x100000\n",
            16 << 20,
            stage.partitions,
        )
        .unwrap();
        let mut rom = *super::rom(&facts).unwrap();
        rom.first_image = 0x1000;
        let placement = placement(&rom, &stage, &table);
        assert_eq!(
            placement,
            BTreeMap::from([
                (Content::Bootloader, 0x1000),
                (Content::PartitionTable, stage.partition_table),
                (Content::Application, 0x20000),
            ])
        );
    }
}
