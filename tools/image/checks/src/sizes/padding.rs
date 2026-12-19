//! Input-free linker ranges, identified by existing boundary contracts, never
//! by output section names: the runtime minimum payload tail and bootstrap
//! alignment between its embedded payload and cold-reference pages.
use oer_tools_analysis_elf::{Executable, LinkedSection as Section};
use oer_tools_chip_facts::StagedBoot;

/// The pages the staged boot's contracts align to, from `[staged]`.
#[derive(Clone, Copy, Debug)]
pub(super) struct Pages {
    /// `[staged] mmu-page-bytes`: stage two's payload fills at least one.
    pub(super) mmu: u64,
    /// `[staged] flash-tuning-page-bytes`: the cold reference starts on one.
    pub(super) flash_tuning: u64,
}

impl Pages {
    pub(super) fn of(staged: &StagedBoot) -> Self {
        Self {
            mmu: u64::from(staged.mmu_page_bytes),
            flash_tuning: u64::from(staged.flash_tuning_page_bytes),
        }
    }
}

pub(super) fn ranges(
    file: &Executable<'_>,
    section: &Section<'_>,
    pages: Pages,
) -> Vec<super::Filler> {
    let mut ranges = Vec::new();
    if let Some((start, end)) = payload_tail(file, section, pages)
        && section.address == start
        && section.address.checked_add(section.size) == Some(end)
        && input_free_zeroes(file, section, start, end)
    {
        ranges.push(super::Filler {
            address: start,
            bytes: end - start,
            contract: "runtime minimum payload boundary".into(),
        });
    }
    if let (Some(start), Some(end)) = (
        file.address("__bootstrap_payload_end"),
        file.address("__bootstrap_flash_tuning_reference_start"),
    ) && start.checked_next_multiple_of(pages.flash_tuning) == Some(end)
        && start < end
        && input_free_zeroes(file, section, start, end)
    {
        ranges.push(super::Filler {
            address: start,
            bytes: end - start,
            contract: "bootstrap cold-reference page alignment".into(),
        });
    }
    ranges
}

fn input_free_zeroes(file: &Executable<'_>, section: &Section<'_>, start: u64, end: u64) -> bool {
    let Some(from) = start
        .checked_sub(section.address)
        .and_then(|n| usize::try_from(n).ok())
    else {
        return false;
    };
    let Some(to) = end
        .checked_sub(section.address)
        .and_then(|n| usize::try_from(n).ok())
    else {
        return false;
    };
    !section.executable
        && !section.nobits
        && section
            .data
            .get(from..to)
            .is_some_and(|bytes| bytes.iter().all(|&b| b == 0))
        && !file.symbols().any(|s| {
            s.defined
                && s.section == Some(section.index)
                && s.size != 0
                && s.address < end
                && s.address
                    .checked_add(s.size)
                    .is_none_or(|last| last > start)
        })
        && file
            .relocations(section.index)
            .is_ok_and(|mut r| !r.any(|rel| rel.at >= start && rel.at < end))
}

/// Where the payload's last section starts: the end of the initialized
/// data, raised to the alignment the link gave that section (the script
/// places it at `ALIGN(end of .data, ALIGNOF(section))`).
fn tail_start(initialized_end: u64, align: u64) -> Option<u64> {
    initialized_end.checked_next_multiple_of(align.max(1))
}

fn payload_tail(file: &Executable<'_>, section: &Section<'_>, pages: Pages) -> Option<(u64, u64)> {
    let start = tail_start(file.address("__runtime_data_load_end")?, section.align)?;
    let image_start = file.address("__runtime_image_start")?;
    let end = file.address("__runtime_payload_end")?;
    (end == start
        .checked_add(1)?
        .max(image_start.checked_add(pages.mmu)?))
    .then_some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The S31's pages, as test data.
    const PAGES: Pages = Pages {
        mmu: 0x1_0000,
        flash_tuning: 0x1000,
    };
    use object::{
        Architecture, BinaryFormat, Endianness, SectionKind, SymbolFlags, SymbolKind, SymbolScope,
        write::{Object, Symbol, SymbolSection},
    };

    fn object(
        name: &str,
        markers: bool,
        input_symbol: bool,
        nonzero: bool,
        writable: bool,
    ) -> Vec<u8> {
        let mut writer = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
        let kind = if writable {
            SectionKind::Data
        } else {
            SectionKind::ReadOnlyData
        };
        let section = writer.add_section(vec![], name.as_bytes().to_vec(), kind);
        let mut bytes = vec![0; 65536];
        if nonzero {
            bytes[100] = 1;
        }
        writer.append_section_data(section, &bytes, 16);
        if markers {
            for (name, value) in [
                ("__runtime_image_start", 0),
                ("__runtime_data_load_end", 0),
                ("__runtime_payload_end", 65536),
            ] {
                writer.add_symbol(Symbol {
                    name: name.as_bytes().to_vec(),
                    value,
                    size: 0,
                    kind: SymbolKind::Data,
                    scope: SymbolScope::Linkage,
                    weak: false,
                    section: SymbolSection::Absolute,
                    flags: SymbolFlags::None,
                });
            }
        }
        if input_symbol {
            writer.add_symbol(Symbol {
                name: b"REAL_OBJECT".to_vec(),
                value: 0,
                size: 4,
                kind: SymbolKind::Data,
                scope: SymbolScope::Linkage,
                weak: false,
                section: SymbolSection::Section(section),
                flags: SymbolFlags::None,
            });
        }
        writer.write().unwrap()
    }

    /// `bytes`, a writer's object at section addresses zero, as the static
    /// executable a link of it at zero is (`e_type` `ET_EXEC`).
    fn image(mut bytes: Vec<u8>) -> Vec<u8> {
        bytes[16..18].copy_from_slice(&2u16.to_le_bytes());
        bytes
    }

    #[test]
    fn linker_boundary_contract_not_section_name_identifies_padding() {
        for (name, writable) in [
            (".runtime.payload_end", false),
            (".renamed.output", false),
            (".inherited_flags", true),
        ] {
            let bytes = object(name, true, false, false, writable);
            let linked = image(bytes);
            let elf = Executable::read(&linked).unwrap();
            let section = elf.sections().find(|s| s.name == name).unwrap();
            assert_eq!(section.writable, writable);
            assert_eq!(ranges(&elf, &section, PAGES).len(), 1);
        }
        for (markers, input, nonzero) in [
            (false, false, false),
            (true, true, false),
            (true, false, true),
        ] {
            let bytes = object(".runtime.payload_end", markers, input, nonzero, false);
            let linked = image(bytes);
            let elf = Executable::read(&linked).unwrap();
            let section = elf
                .sections()
                .find(|s| s.name == ".runtime.payload_end")
                .unwrap();
            assert!(ranges(&elf, &section, PAGES).is_empty());
        }
    }

    #[test]
    fn bootstrap_alignment_ignores_real_contents_and_relocations_outside_the_gap() {
        for conflict in [false, true] {
            let mut writer =
                Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
            let section = writer.add_section(
                vec![],
                b".arbitrary.constants".to_vec(),
                SectionKind::ReadOnlyData,
            );
            writer.append_section_data(section, &[0; 8192], 16);
            for (name, value) in [
                ("__bootstrap_payload_end", 128),
                ("__bootstrap_flash_tuning_reference_start", 4096),
            ] {
                writer.add_symbol(Symbol {
                    name: name.as_bytes().to_vec(),
                    value,
                    size: 0,
                    kind: SymbolKind::Data,
                    scope: SymbolScope::Linkage,
                    weak: false,
                    section: SymbolSection::Absolute,
                    flags: SymbolFlags::None,
                });
            }
            let value = if conflict { 1000 } else { 4096 };
            let target = writer.add_symbol(Symbol {
                name: b"ACTUAL_CONSTANT".to_vec(),
                value,
                size: 4,
                kind: SymbolKind::Data,
                scope: SymbolScope::Linkage,
                weak: false,
                section: SymbolSection::Section(section),
                flags: SymbolFlags::None,
            });
            writer
                .add_relocation(
                    section,
                    object::write::Relocation {
                        offset: value,
                        symbol: target,
                        addend: 0,
                        flags: object::RelocationFlags::Elf {
                            r_type: object::elf::R_RISCV_32,
                        },
                    },
                )
                .unwrap();
            let bytes = writer.write().unwrap();
            let linked = image(bytes);
            let elf = Executable::read(&linked).unwrap();
            let section = elf
                .sections()
                .find(|s| s.name == ".arbitrary.constants")
                .unwrap();
            let found = ranges(&elf, &section, PAGES);
            assert_eq!(found.len(), usize::from(!conflict));
            if !conflict {
                assert_eq!((found[0].address, found[0].bytes), (128, 3968));
            }
        }
    }

    #[test]
    fn the_tail_starts_at_its_section_s_alignment() {
        assert_eq!(tail_start(0x5001_0042, 0), Some(0x5001_0042));
        assert_eq!(tail_start(0x5001_0042, 1), Some(0x5001_0042));
        assert_eq!(tail_start(0x5001_0042, 16), Some(0x5001_0050));
        assert_eq!(tail_start(u64::MAX, 16), None);
    }

    #[test]
    fn each_page_is_read_from_its_own_fact() {
        let mut staged = oer_tools_chip_facts::tracked::facts("esp32s31")
            .unwrap()
            .0
            .staged
            .unwrap();
        staged.mmu_page_bytes = 0x2_0000;
        staged.flash_tuning_page_bytes = 0x400;
        let pages = Pages::of(&staged);
        assert_eq!((pages.mmu, pages.flash_tuning), (0x2_0000, 0x400));
    }

    /// A payload tail of `align` placed at 0x40, the initialized data ending
    /// at 0x21 and the payload at one MMU page from the image's start.
    fn aligned_tail(align: u64) -> Vec<u8> {
        let mut writer = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
        let section = writer.add_section(
            vec![],
            b".runtime.payload_end".to_vec(),
            SectionKind::ReadOnlyData,
        );
        writer.append_section_data(section, &vec![0; 0x1_0000 - 0x40], align);
        for (name, value) in [
            ("__runtime_image_start", 0),
            ("__runtime_data_load_end", 0x21),
            ("__runtime_payload_end", 0x1_0000),
        ] {
            writer.add_symbol(Symbol {
                name: name.as_bytes().to_vec(),
                value,
                size: 0,
                kind: SymbolKind::Data,
                scope: SymbolScope::Linkage,
                weak: false,
                section: SymbolSection::Absolute,
                flags: SymbolFlags::None,
            });
        }
        let mut bytes = image(writer.write().unwrap());
        // ELF32: e_shoff at 0x20, e_shentsize at 0x2e; sh_addr at 0x0c.
        let elf = Executable::read(&bytes).unwrap();
        let index = elf
            .sections()
            .find(|s| s.name == ".runtime.payload_end")
            .unwrap()
            .index
            .get();
        let table = u32::from_le_bytes(bytes[0x20..0x24].try_into().unwrap()) as usize;
        let entry = u16::from_le_bytes(bytes[0x2e..0x30].try_into().unwrap()) as usize;
        let at = table + index * entry + 0x0c;
        bytes[at..at + 4].copy_from_slice(&0x40u32.to_le_bytes());
        bytes
    }

    #[test]
    fn the_tail_is_found_at_its_section_s_own_alignment() {
        // Aligned to 64, the tail starts at 0x40, where the link put it.
        let bytes = aligned_tail(64);
        let elf = Executable::read(&bytes).unwrap();
        let section = elf
            .sections()
            .find(|s| s.name == ".runtime.payload_end")
            .unwrap();
        assert_eq!((section.address, section.align), (0x40, 64));
        let found = ranges(&elf, &section, PAGES);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].address, found[0].bytes), (0x40, 0x1_0000 - 0x40));
        // Aligned to 16, the tail would start at 0x30: the section at 0x40
        // is not it.
        let bytes = aligned_tail(16);
        let elf = Executable::read(&bytes).unwrap();
        let section = elf
            .sections()
            .find(|s| s.name == ".runtime.payload_end")
            .unwrap();
        assert!(ranges(&elf, &section, PAGES).is_empty());
    }

    #[test]
    fn the_pages_are_the_facts() {
        // The tail fills one MMU page from the image's start: another page
        // is another contract.
        let elf = image(object(".runtime.payload_end", true, false, false, false));
        let elf = Executable::read(&elf).unwrap();
        let section = elf
            .sections()
            .find(|s| s.name == ".runtime.payload_end")
            .unwrap();
        let half = Pages {
            mmu: 0x8000,
            ..PAGES
        };
        assert!(ranges(&elf, &section, half).is_empty());
        // The cold reference starts on the flash tuning page.
        let mut writer = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
        let constants =
            writer.add_section(vec![], b".constants".to_vec(), SectionKind::ReadOnlyData);
        writer.append_section_data(constants, &[0; 8192], 16);
        for (name, value) in [
            ("__bootstrap_payload_end", 128),
            ("__bootstrap_flash_tuning_reference_start", 2048),
        ] {
            writer.add_symbol(Symbol {
                name: name.as_bytes().to_vec(),
                value,
                size: 0,
                kind: SymbolKind::Data,
                scope: SymbolScope::Linkage,
                weak: false,
                section: SymbolSection::Absolute,
                flags: SymbolFlags::None,
            });
        }
        let linked = image(writer.write().unwrap());
        let elf = Executable::read(&linked).unwrap();
        let section = elf.sections().find(|s| s.name == ".constants").unwrap();
        assert!(ranges(&elf, &section, PAGES).is_empty());
        let small = Pages {
            flash_tuning: 0x800,
            ..PAGES
        };
        assert_eq!(ranges(&elf, &section, small).len(), 1);
    }
}
