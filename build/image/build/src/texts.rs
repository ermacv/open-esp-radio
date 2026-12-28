//! The texts of an image: their tables into `texts.json`, and the name of each into the word
//! that its image says it by.
//!
//! The name is written behind the link into what is flashed: into the flat runtime before its
//! CRC is taken, and into the bootstrap's segments as they are encoded. The linked ELFs stay as
//! the linker left them, since what it keeps of them is held to their digests.

use oer_analysis_elf::{Executable, ProgramHeader, ProgramHeaderKind};
use oer_build_chip_facts::sections::{LinkSymbols, SectionImage};
use oer_build_image_bundle::texts::ImageTexts;
use oer_protocols_host_link_line::SECTION;

use crate::Result;

/// The scripts' names for the words that this and the packer write.
pub(crate) fn symbols() -> Result<LinkSymbols> {
    Ok(oer_build_chip_facts::sections::family()?.link.symbols)
}

/// The table of the linked image `elf`.
pub(crate) fn of(elf: &[u8]) -> Result<ImageTexts> {
    let file = Executable::read(elf)?;
    let section = file
        .section_by_name(SECTION)
        .ok_or_else(|| format!("the image has no `{SECTION}` section"))?;
    if section.allocated {
        return Err(
            format!("`{SECTION}` takes memory of the image: its link does not know it").into(),
        );
    }
    ImageTexts::of(section.data)
}

fn address(file: &Executable<'_>, symbol: &str) -> Result<u64> {
    file.address(symbol)
        .ok_or_else(|| format!("the image has no `{symbol}`").into())
}

/// Write the name of `texts` into the flat runtime `flat` of the ELF `elf`, whose header has its
/// CRC word at `crc_offset`: by that word it is known where the flat image begins.
pub(crate) fn name_runtime(
    texts: &ImageTexts,
    symbols: &LinkSymbols,
    elf: &[u8],
    crc_offset: u32,
    flat: &mut [u8],
) -> Result<()> {
    let file = Executable::read(elf)?;
    let at = in_flat(
        loaded(&file, address(&file, &symbols.texts_name)?)?,
        address(&file, &symbols.payload_crc32)?,
        crc_offset,
    )?;
    store(texts, flat, at)
}

/// Where the octet of the constants that is at `address` as the program runs is loaded: the
/// entry of an image whose `.rodata` runs elsewhere copies them from there.
fn loaded(file: &Executable<'_>, at: u64) -> Result<u64> {
    let family = oer_build_chip_facts::sections::family()?;
    let span = family
        .sections
        .iter()
        .find(|span| span.image == SectionImage::Runtime && span.id == "rodata")
        .ok_or("the runtime's `[[sections]]` name no `rodata`")?;
    let (Some([start, _]), Some([load, _])) = (&span.bounds, &span.load) else {
        return Err("the span `rodata` has no bounds or no load bounds".into());
    };
    from_run_to_load(at, address(file, start)?, address(file, load)?)
}

/// The load address of `at`, of a section that runs at `start` and is loaded at `load`.
fn from_run_to_load(at: u64, start: u64, load: u64) -> Result<u64> {
    at.checked_sub(start)
        .and_then(|within| within.checked_add(load))
        .ok_or_else(|| "the word of the texts' name lies outside of the constants".into())
}

/// Where the word at the address `word` lies in a flat image that has the word at `crc` at its
/// octet `crc_offset`.
fn in_flat(word: u64, crc: u64, crc_offset: u32) -> Result<u64> {
    word.checked_add(crc_offset.into())
        .and_then(|at| at.checked_sub(crc))
        .ok_or_else(|| "the word of the texts' name lies before the runtime image".into())
}

/// Write the name of `texts` into the segment of the ELF `elf` that loads its word.
pub(crate) fn name_bootstrap(
    texts: &ImageTexts,
    symbols: &LinkSymbols,
    elf: &mut [u8],
) -> Result<()> {
    let file = Executable::read(elf)?;
    let address = address(&file, &symbols.texts_name)?;
    let at = in_file(&file.program_headers(), address)?;
    store(texts, elf, at)
}

/// Where the octet that `headers` load to `address` lies in their file.
fn in_file(headers: &[ProgramHeader], address: u64) -> Result<u64> {
    headers
        .iter()
        .filter(|header| header.kind == ProgramHeaderKind::Load)
        .find_map(|header| {
            let within = address.checked_sub(header.address)?;
            (within < header.file_size).then(|| header.file_offset.checked_add(within))?
        })
        .ok_or_else(|| "no segment of the bootstrap loads the word of the texts' name".into())
}

fn store(texts: &ImageTexts, image: &mut [u8], at: u64) -> Result<()> {
    let at = usize::try_from(at)?;
    let word = at
        .checked_add(4)
        .and_then(|end| image.get_mut(at..end))
        .ok_or("the word of the texts' name lies outside of the image")?;
    // Of the link it holds zeros: anything else is another's.
    if word != [0; 4] {
        return Err("the word of the texts' name is not the zero of the link".into());
    }
    word.copy_from_slice(&texts.name()?.0.to_le_bytes());
    Ok(())
}

#[cfg(test)]
mod tests;
