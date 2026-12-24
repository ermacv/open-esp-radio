//! The second-stage bootloader: a fact of the vendor's SDK, not of the
//! chip. The ROM loads it ([`oer_build_chip_facts::RomBoot`]); it reads the
//! partition table at its offset, reads the application image's header,
//! loads the application and keeps parts of the chip's memory while it
//! runs. Its file is `second-stage.toml` beside the chip's partition table
//! ([`file`]); it names no table.
//!
//! What it keeps of the memory joins the chip's facts here, in a function
//! of both: the SRAM the bootstrap links in ([`bootstrap_sram`]) and the
//! boot's stage word below the retained tail ([`boot_stage_word`]).

use alloc::{format, string::String};
use core::num::NonZeroU8;

use oer_build_chip_facts::{FlashMode, Kept, Memory, Region, Result, Rom, Source, Widths};
use serde::Deserialize;

/// Format of `second-stage.toml`.
pub const SCHEMA: u32 = 1;

/// The second stage of chip `chip`, relative to the root.
pub fn file(chip: &str) -> String {
    format!("{}/second-stage.toml", crate::directory(chip))
}

/// The second stage of chip `chip` that `source` reads.
pub fn read(source: &mut dyn Source, chip: &str) -> Result<SecondStage> {
    let file = file(chip);
    let text = source.read(&file)?;
    SecondStage::of(&file, &text)
}

/// A chip's second-stage bootloader, as its SDK states it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SecondStage {
    /// Its file, relative to the root.
    pub file: String,
    /// The SDK's revision every value is cited at: the pinned binary's.
    pub revision: String,
    /// Where the binary comes from.
    pub loader: Loader,
    /// The flash offset it reads the partition table at.
    pub partition_table: u32,
    /// The application image's header it reads.
    pub application_header: ApplicationHeader,
    /// What it keeps of the chip's memory; `None` where no image of ours is
    /// linked against it (a peer chip's).
    pub memory: Option<LoaderMemory>,
}

/// Where a second stage's binary comes from.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub enum Loader {
    /// The bootloader `espflash` of this version bundles for the chip,
    /// which the image pipeline writes.
    Espflash(String),
    /// The image's own SDK build.
    Build,
}

/// The flash settings of the application image's header the second stage
/// reads; the flash's size is the module's.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct ApplicationHeader {
    pub mode: FlashMode,
    /// The SPI clock, in MHz.
    pub frequency_mhz: u32,
}

/// What a second stage keeps of the chip's memory and requires of an
/// image.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct LoaderMemory {
    /// The mapped segments of an application image it loads. These are
    /// image records, not MMU pages or ELF executable sections.
    pub mapped_segments: NonZeroU8,
    /// The end of the SDK's application memory map: the internal SRAM from
    /// here up it keeps for itself and the ROM's boot stacks and data.
    pub application_sram_end: u32,
    /// The start of its own code: it runs from here while it loads the
    /// bootstrap image, so every segment of that image ends below it.
    pub loader_start: u32,
    /// The bytes at the end of the retained memory it and the RTC timer
    /// keep.
    pub retained_reserved_tail: u32,
}

/// `second-stage.toml` as it states it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Stated {
    schema: u32,
    revision: String,
    loader: Loader,
    partition_table: u32,
    application_header: ApplicationHeader,
    memory: Option<LoaderMemory>,
}

impl SecondStage {
    /// The second stage of `text`, the file `file`: refused unless it is
    /// of [`SCHEMA`] and names one full SDK revision.
    pub fn of(file: &str, text: &str) -> Result<Self> {
        let stated: Stated = toml::from_str(text).map_err(|error| format!("{file}: {error}"))?;
        if stated.schema != SCHEMA {
            return Err(format!(
                "{file}: schema {} is not the second stage's schema {SCHEMA}",
                stated.schema
            )
            .into());
        }
        if stated.revision.len() != 40
            || !stated
                .revision
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(format!(
                "{file}: revision `{}` is not a full lowercase commit id",
                stated.revision
            )
            .into());
        }
        Ok(Self {
            file: file.into(),
            revision: stated.revision,
            loader: stated.loader,
            partition_table: stated.partition_table,
            application_header: stated.application_header,
            memory: stated.memory,
        })
    }

    /// What it keeps of the chip's memory, or the refusal of a reader that
    /// needs it.
    pub fn memory(&self) -> Result<&LoaderMemory> {
        self.memory
            .as_ref()
            .ok_or_else(|| format!("{} states no `[memory]`", self.file).into())
    }
}

/// The internal SRAM the bootstrap links in: from the chip's internal SRAM
/// origin up to `stage`'s application SRAM end, holding the start of its
/// loader and clear of every range `rom` keeps until stage two starts.
pub fn bootstrap_sram(memory: &Memory, rom: Option<&Rom>, stage: &SecondStage) -> Result<Region> {
    let kept = stage.memory()?;
    let internal = memory.internal_sram;
    let end = kept.application_sram_end;
    if end <= internal.origin() || end > internal.end() {
        return Err(format!(
            "{}: `application-sram-end` {end:#010x} must lie in the internal SRAM \
             {:#010x}..{:#010x}",
            stage.file,
            internal.origin(),
            internal.end()
        )
        .into());
    }
    let sram = Region::new(
        internal.origin(),
        end.checked_sub(internal.origin())
            .ok_or("application SRAM end precedes its origin")?,
    )?;
    if !sram.contains_range(u64::from(kept.loader_start), u64::from(sram.end())) {
        return Err(format!(
            "{}: the second-stage loader must start in the bootstrap's SRAM",
            stage.file
        )
        .into());
    }
    for range in rom.map_or(&[][..], |rom| &rom.sram) {
        if range.kept == Kept::Bootstrap && range.start < sram.end() && sram.origin() < range.end {
            return Err(format!(
                "the ROM keeps `{}` {:#010x}..{:#010x} until stage two starts, inside the \
                 bootstrap's SRAM {:#010x}..{:#010x}",
                range.name,
                range.start,
                range.end,
                sram.origin(),
                sram.end()
            )
            .into());
        }
    }
    Ok(sram)
}

/// The bytes the bootstrap counts the starts in, and hands on
/// where each hart stood and the slow clock's rate: seven words
/// (`oer_soc_espressif_family_contracts_layout::starts::StartWords`).
pub const START_BYTES: u32 = 7 * Widths::WORD_BYTES;

/// The address of the bootstrap's count of the starts: [`START_BYTES`] right
/// below the boot's stage word.
pub fn start_words(memory: &Memory, stage: &SecondStage) -> Result<u32> {
    let word = boot_stage_word(memory, stage)?;
    memory
        .retained
        .and_then(|retained| {
            word.checked_sub(START_BYTES)
                .filter(|start| *start >= retained.origin())
        })
        .ok_or_else(|| {
            format!(
                "{}: the retained memory below the boot's stage word at {word:#010x} has no \
                 room for the count of the starts",
                stage.file
            )
            .into()
        })
}

/// The address of the boot's stage word
/// (`oer_soc_espressif_family_contracts_layout::boot_stage`), one word of the ISA
/// ([`Widths::WORD_BYTES`]): the last word of the
/// chip's retained memory below `stage`'s reserved tail.
pub fn boot_stage_word(memory: &Memory, stage: &SecondStage) -> Result<u32> {
    let tail = stage.memory()?.retained_reserved_tail;
    let retained = memory
        .retained
        .ok_or("the boot's stage word needs the chip's retained memory")?;
    retained
        .end()
        .checked_sub(tail)
        .and_then(|below| below.checked_sub(Widths::WORD_BYTES))
        .filter(|word| *word >= retained.origin())
        .ok_or_else(|| {
            format!(
                "{}: the retained tail of {tail} bytes leaves no room for the boot's stage \
                 word in the retained memory {:#010x}..{:#010x}",
                stage.file,
                retained.origin(),
                retained.end()
            )
            .into()
        })
}

#[cfg(test)]
mod tests;
