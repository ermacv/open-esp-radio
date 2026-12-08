//! The order in which the extensions decoded beside the base are asked: a
//! 16-bit encoding of Zcb, Zcmt or Zcmp, sorted out before C's forms
//! ([`crate::compressed`]), whose map gives those spaces to other forms; a
//! 32-bit word of a trap return, Zba, Zbb, Zbs, Zicsr or Zifencei. Each
//! extension names its own encodings in its module; this one names none.
use crate::{Extensions, Instruction, TableJump};

/// How a word falls into the extension spaces.
pub(crate) enum Classified {
    /// The instruction and the extensions its encoding needs beside the
    /// base and, for a 16-bit encoding, C.
    Found(Instruction, Extensions),
    /// A Zcmt table jump: named, not decoded.
    TableJump(TableJump),
    /// Inside a space this module owns but not a supported encoding.
    Reserved,
    /// Not an extension encoding; the base decoder applies.
    Base,
}

/// Classify one instruction's bytes, `length` long.
pub(crate) fn classify(bytes: &[u8], length: crate::Length) -> Classified {
    let found = match length {
        crate::Length::Bits16 => bytes
            .first_chunk()
            .map(|half| compressed(u32::from(u16::from_le_bytes(*half)))),
        crate::Length::Bits32 => {
            bytes
                .first_chunk()
                .map(|raw| match word(u32::from_le_bytes(*raw)) {
                    Some((instruction, needs)) => Classified::Found(instruction, needs),
                    None => Classified::Base,
                })
        }
    };
    found.unwrap_or(Classified::Base)
}

/// A 16-bit encoding of an extension's space, or the base's.
fn compressed(word: u32) -> Classified {
    crate::zcb::half(word)
        .or_else(|| crate::zcmt::half(word))
        .or_else(|| crate::zcmp::half(word))
        .unwrap_or(Classified::Base)
}

/// The table jump `bytes` encode, if they encode one.
pub(crate) fn table_jump(bytes: &[u8], length: crate::Length) -> Option<crate::TableJump> {
    match classify(bytes, length) {
        Classified::TableJump(jump) => Some(jump),
        Classified::Found(..) | Classified::Reserved | Classified::Base => None,
    }
}

/// A 32-bit word of an extension, with the extensions it needs.
fn word(word: u32) -> Option<(Instruction, Extensions)> {
    crate::trap_return::word(word)
        .or_else(|| crate::zba::word(word))
        .or_else(|| crate::zbb::word(word))
        .or_else(|| crate::zbs::word(word))
        .or_else(|| crate::zicsr::word(word))
        .or_else(|| crate::zifencei::word(word))
}

#[cfg(test)]
mod tests;
