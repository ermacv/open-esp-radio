//! Classification of raw ELF inventory values, without parsing another file.
use object::elf;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SymbolSection {
    Undefined,
    Absolute,
    Common,
    Section(u32),
    /// XINDEX without its extended table entry; never a section index.
    Extended,
    Reserved(u16),
}

impl SymbolSection {
    pub fn index(self) -> Option<u32> {
        match self {
            Self::Section(index) => Some(index),
            _ => None,
        }
    }

    pub fn is_defined(self) -> bool {
        self != Self::Undefined
    }
}

/// XINDEX uses the supplied extended index even inside the reserved range.
/// UNDEF, ABS, COMMON and other reserved values do not name sections.
pub fn symbol_section(raw: u16, extended: Option<u32>) -> SymbolSection {
    match elf::SymbolSection(raw) {
        elf::SHN_UNDEF => SymbolSection::Undefined,
        elf::SHN_ABS => SymbolSection::Absolute,
        elf::SHN_COMMON => SymbolSection::Common,
        elf::SHN_XINDEX => extended.map_or(SymbolSection::Extended, SymbolSection::Section),
        index if index.0 < elf::SHN_LORESERVE => SymbolSection::Section(u32::from(index.0)),
        other => SymbolSection::Reserved(other.0),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SectionFlags(pub u64);

impl SectionFlags {
    pub fn allocated(self) -> bool {
        self.0 & elf::SHF_ALLOC.0 != 0
    }

    pub fn executable(self) -> bool {
        self.0 & elf::SHF_EXECINSTR.0 != 0
    }

    pub fn writable(self) -> bool {
        self.0 & elf::SHF_WRITE.0 != 0
    }

    pub fn strings(self) -> bool {
        self.0 & elf::SHF_STRINGS.0 != 0
    }

    pub fn tls(self) -> bool {
        self.0 & elf::SHF_TLS.0 != 0
    }

    /// `SHF_COMPRESSED`: the bytes hold a compression header and data.
    pub fn compressed(self) -> bool {
        self.0 & elf::SHF_COMPRESSED.0 != 0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObjectKind {
    Relocatable,
    Executable,
    Other(u16),
}

pub fn object_kind(raw: u16) -> ObjectKind {
    match elf::FileType(raw) {
        elf::ET_REL => ObjectKind::Relocatable,
        elf::ET_EXEC => ObjectKind::Executable,
        other => ObjectKind::Other(other.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extended_indices_and_special_definitions_are_distinct() {
        assert_eq!(
            symbol_section(elf::SHN_XINDEX.0, Some(70_000)).index(),
            Some(70_000)
        );
        assert_eq!(
            symbol_section(elf::SHN_XINDEX.0, None),
            SymbolSection::Extended
        );
        for (raw, expected) in [
            (elf::SHN_UNDEF.0, SymbolSection::Undefined),
            (elf::SHN_ABS.0, SymbolSection::Absolute),
            (elf::SHN_COMMON.0, SymbolSection::Common),
        ] {
            let section = symbol_section(raw, Some(123));
            assert_eq!(section, expected);
            assert_eq!(section.index(), None);
        }
        assert_eq!(symbol_section(7, None).index(), Some(7));
        assert_eq!(symbol_section(elf::SHN_LORESERVE, None).index(), None);
    }

    #[test]
    fn section_storage_and_flags_keep_their_classification() {
        assert_eq!(
            crate::SectionKind::of(elf::SHT_NOBITS.0),
            crate::SectionKind::NoBits
        );
        assert_eq!(
            crate::SectionKind::of(elf::SHT_PROGBITS.0),
            crate::SectionKind::Program
        );
        for (raw, expected) in [
            (elf::SHF_ALLOC, [true, false, false, false, false]),
            (elf::SHF_EXECINSTR, [false, true, false, false, false]),
            (elf::SHF_WRITE, [false, false, true, false, false]),
            (elf::SHF_STRINGS, [false, false, false, true, false]),
            (elf::SHF_TLS, [false, false, false, false, true]),
            (
                elf::SHF_ALLOC | elf::SHF_WRITE | elf::SHF_TLS,
                [true, false, true, false, true],
            ),
            (elf::SectionFlags(0), [false; 5]),
        ] {
            let flags = SectionFlags(raw.0);
            assert_eq!(
                [
                    flags.allocated(),
                    flags.executable(),
                    flags.writable(),
                    flags.strings(),
                    flags.tls(),
                ],
                expected
            );
        }
    }
}
