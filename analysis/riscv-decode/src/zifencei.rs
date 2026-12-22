//! Zifencei: `fence.i`.
use crate::Extension;
use crate::{Extensions, Instruction};
use oer_portable_values_bounded::bits::U8;

/// `fence.i`, if `word` encodes it.
///
/// SOURCE: the unprivileged ISA, Zifencei: `fence.i` is MISC-MEM with
/// funct3 001. "The unused fields in the FENCE.I instruction, imm[11:0],
/// rs1, and rd, are reserved for finer-grain fences in future extensions.
/// For forward compatibility, base implementations shall ignore these
/// fields": any value of them is `fence.i`.
pub(crate) fn word(word: u32) -> Option<(Instruction, Extensions)> {
    (U8::<7>::field_u32::<0>(word).get() == 0x0f && U8::<3>::field_u32::<12>(word).get() == 1)
        .then_some((Instruction::Zifencei, Extension::Zifencei.set()))
}
