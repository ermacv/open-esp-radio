//! Zcmt: the table jumps, recognised and not decoded (they need the `jvt`
//! CSR's table). Decoding them is a change of this file.
use crate::extensions::Classified;
use oer_portable_values_bounded::bits::U8;

/// A Zcmt table jump: `cm.jt` or `cm.jalt`, a jump or a call through the
/// table whose base the CSR `jvt` holds. This crate names it and decodes
/// it into no instruction.
///
/// SOURCE: The RISC-V Instruction Set Manual, Volume I: Unprivileged ISA
/// (version 20250508), "Zcmt" (`cm.jt`, `cm.jalt`): one 16-bit encoding in
/// quadrant 2 with `funct3` 101 and bits 12:10 000, the table's index in
/// bits 9:2; an index below 32 is `cm.jt`, from 32 `cm.jalt`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TableJump {
    pub index: u8,
}

impl TableJump {
    /// Whether it links `ra`: `cm.jalt`.
    pub const fn links(self) -> bool {
        self.index >= 32
    }
}

/// The table jump a 16-bit `word` encodes, if it is one.
pub(crate) fn half(word: u32) -> Option<Classified> {
    (U8::<2>::field_u32::<0>(word).get() == 2
        && U8::<3>::field_u32::<13>(word).get() == 5
        && U8::<6>::field_u32::<10>(word).get() == 0b101000)
        .then(|| {
            Classified::TableJump(TableJump {
                index: U8::<8>::field_u32::<2>(word).get(),
            })
        })
}
