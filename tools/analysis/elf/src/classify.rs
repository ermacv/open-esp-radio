//! Classification of raw ELF section flags.
use object::elf;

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

#[cfg(test)]
mod tests {
    use super::*;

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
