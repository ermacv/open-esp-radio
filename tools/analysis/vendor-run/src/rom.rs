//! The ROM as the evaluator's memory, laid out from its ELF by sections, as
//! the ROM's own startup lays it: its code, its constants, and its RAM
//! (each `.data` section's bytes copied to its RAM address, the rest of
//! its RAM zeroed), with the tool's stack below the ROM's RAM.
//!
//! The ROM ELF's program headers give its RAM data a file size of zero:
//! the bytes are in the sections, whose flags do not say which are loaded
//! (the `.data` sections carry no `ALLOC`). So each section is placed by
//! its name's family, and every section that is not placed is named in
//! [`Rom::skipped`].

use std::collections::BTreeMap;

use oer_tools_analysis_elf::{Elf, SectionKind, SymbolKind};
use oer_tools_analysis_riscv_execute::{Contents, Memory, Segment};

/// The tool's stack: 64 KiB, enough for a PHY function's frames (the
/// ROM's own stacks are 8 KiB each).
pub const STACK_BYTES: u32 = 0x1_0000;

/// One function of the ROM's symbol table.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Function {
    pub start: u32,
    pub end: u32,
    pub name: String,
}

/// The ROM laid out for a run.
#[derive(Clone, Debug)]
pub struct Rom {
    /// Its code, constants and RAM, and the tool's stack.
    pub memory: Memory,
    /// The top of the tool's stack: the entry's `sp`.
    pub stack_top: u32,
    /// Each function by its first address.
    functions: BTreeMap<u32, Function>,
    /// The sections not placed, by name.
    pub skipped: Vec<String>,
}

/// Where a section goes.
enum Place {
    Code,
    ReadOnly,
    Ram,
    Skipped,
}

fn place(name: &str, executable: bool, kind: SectionKind) -> Place {
    match kind {
        SectionKind::Program | SectionKind::NoBits if executable => Place::Code,
        SectionKind::Program if name.starts_with(".rodata") => Place::ReadOnly,
        SectionKind::Program | SectionKind::NoBits
            if name.starts_with(".data")
                || name.starts_with(".bss")
                || name.starts_with(".stack") =>
        {
            Place::Ram
        }
        _ => Place::Skipped,
    }
}

impl Rom {
    /// The ROM of `bytes`, its RAM within the chip's internal SRAM
    /// `sram` (origin and end).
    ///
    /// # Errors
    ///
    /// Not an RV32 executable; a section outside the address space; two
    /// RAM sections that give one byte two values; RAM outside `sram`; no
    /// room for the stack below the RAM; a layout the evaluator refuses.
    pub fn load(bytes: &[u8], sram: (u32, u32)) -> Result<Self, String> {
        let elf = Elf::executable(bytes).map_err(|error| error.to_string())?;
        let mut segments = Vec::new();
        let mut ram: Vec<(u32, u32, Option<&[u8]>)> = Vec::new();
        let mut skipped = Vec::new();
        for section in elf.sections() {
            if section.size == 0 {
                continue;
            }
            let base = u32::try_from(section.address)
                .map_err(|_| format!("{} lies outside RV32's addresses", section.name))?;
            let size = u32::try_from(section.size)
                .map_err(|_| format!("{} is larger than RV32's addresses", section.name))?;
            match place(section.name, section.executable, section.kind) {
                Place::Code => {
                    segments.push(Segment::new(base, Contents::Code(section.data.to_vec())));
                }
                Place::ReadOnly => segments.push(Segment::new(
                    base,
                    Contents::ReadOnly(section.data.to_vec()),
                )),
                Place::Ram => ram.push((
                    base,
                    size,
                    (section.kind == SectionKind::Program).then_some(section.data),
                )),
                Place::Skipped => skipped.push(section.name.to_owned()),
            }
        }
        let (ram_base, ram_bytes) = ram_image(&ram)?;
        let ram_end = ram_base
            .checked_add(u32::try_from(ram_bytes.len()).map_err(|_| "the RAM is too large")?)
            .ok_or("the RAM ends past RV32's addresses")?;
        if ram_base < sram.0 || ram_end > sram.1 {
            return Err(format!(
                "the ROM's RAM {ram_base:#010x}..{ram_end:#010x} lies outside the internal SRAM"
            ));
        }
        let stack_base = ram_base
            .checked_sub(STACK_BYTES)
            .filter(|&base| base >= sram.0)
            .ok_or("no room for the stack below the ROM's RAM")?;
        segments.push(Segment::new(ram_base, Contents::Data(ram_bytes)));
        segments.push(Segment::stack(stack_base, STACK_BYTES));
        let memory = Memory::new(segments).map_err(|layout| format!("{layout:?}"))?;
        let functions = elf
            .symbols()
            .filter(|symbol| symbol.kind == SymbolKind::Text && symbol.defined && symbol.size > 0)
            .filter_map(|symbol| {
                let start = u32::try_from(symbol.address).ok()?;
                let end = start.checked_add(u32::try_from(symbol.size).ok()?)?;
                Some((
                    start,
                    Function {
                        start,
                        end,
                        name: symbol.name.to_owned(),
                    },
                ))
            })
            .collect();
        Ok(Self {
            memory,
            stack_top: ram_base,
            functions,
            skipped,
        })
    }

    /// The function named `name`'s first address.
    pub fn function(&self, name: &str) -> Option<u32> {
        self.functions
            .values()
            .find(|function| function.name == name)
            .map(|function| function.start)
    }

    /// The function whose code holds `address`.
    pub fn function_at(&self, address: u32) -> Option<&Function> {
        self.functions
            .range(..=address)
            .next_back()
            .map(|(_, function)| function)
            .filter(|function| address < function.end)
    }
}

/// One RAM image over every RAM section: zero where no section gives a
/// byte, each section's bytes where it does.
fn ram_image(sections: &[(u32, u32, Option<&[u8]>)]) -> Result<(u32, Vec<u8>), String> {
    let base = sections
        .iter()
        .map(|(base, _, _)| *base)
        .min()
        .ok_or("the ROM has no RAM section")?;
    let end = sections
        .iter()
        .map(|(base, size, _)| base.checked_add(*size))
        .try_fold(base, |end, section| section.map(|section| end.max(section)))
        .ok_or("a RAM section ends past RV32's addresses")?;
    let length = usize::try_from(end.wrapping_sub(base)).map_err(|_| "the RAM is too large")?;
    let mut bytes = vec![0_u8; length];
    let mut given: Vec<Option<u8>> = vec![None; length];
    for (section_base, _, data) in sections {
        let Some(data) = data else { continue };
        let offset =
            usize::try_from(section_base.wrapping_sub(base)).map_err(|_| "the RAM is too large")?;
        for (index, &byte) in data.iter().enumerate() {
            let at = offset.checked_add(index).ok_or("the RAM is too large")?;
            match given.get_mut(at) {
                Some(slot @ None) => *slot = Some(byte),
                Some(Some(earlier)) if *earlier == byte => {}
                Some(Some(_)) => {
                    return Err(format!(
                        "two RAM sections give {:#010x} two values",
                        u32::try_from(at)
                            .ok()
                            .and_then(|at| base.checked_add(at))
                            .unwrap_or(base)
                    ));
                }
                None => return Err("a RAM section's bytes pass its size".to_owned()),
            }
            if let Some(place) = bytes.get_mut(at) {
                *place = byte;
            }
        }
    }
    Ok((base, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ram_is_zero_where_no_section_gives_a_byte() {
        let (base, bytes) = ram_image(&[
            (0x100, 4, None),
            (0x108, 2, Some(&[1, 2])),
            (0x104, 2, None),
        ])
        .unwrap();
        assert_eq!(base, 0x100);
        assert_eq!(bytes, [0, 0, 0, 0, 0, 0, 0, 0, 1, 2]);
    }

    #[test]
    fn two_sections_that_agree_on_a_byte_share_it_and_two_that_differ_are_refused() {
        assert!(ram_image(&[(0x100, 2, Some(&[1, 2])), (0x101, 1, Some(&[2]))]).is_ok());
        assert_eq!(
            ram_image(&[(0x100, 2, Some(&[1, 2])), (0x101, 1, Some(&[3]))]),
            Err("two RAM sections give 0x00000101 two values".to_owned())
        );
        assert!(ram_image(&[]).is_err());
    }

    #[test]
    fn sections_are_placed_by_their_family() {
        assert!(matches!(
            place(".text", true, SectionKind::Program),
            Place::Code
        ));
        assert!(matches!(
            place(".rodata.interface", false, SectionKind::Program),
            Place::ReadOnly
        ));
        assert!(matches!(
            place(".data_phyrom", false, SectionKind::Program),
            Place::Ram
        ));
        assert!(matches!(
            place(".bss_shared_bufs", false, SectionKind::NoBits),
            Place::Ram
        ));
        assert!(matches!(
            place(".stack_pro", false, SectionKind::NoBits),
            Place::Ram
        ));
        assert!(matches!(
            place(".eh_frame", false, SectionKind::Program),
            Place::Skipped
        ));
        assert!(matches!(
            place(".symtab", false, SectionKind::SymbolTable),
            Place::Skipped
        ));
    }
}
