//! Zifencei: `fence.i`.
use crate::Extension;
use crate::{Extensions, Instruction, field};

/// `fence.i`, if `word` encodes it.
///
/// SOURCE: the unprivileged ISA, Zifencei: `fence.i` is MISC-MEM with
/// funct3 001. "The unused fields in the FENCE.I instruction, imm[11:0],
/// rs1, and rd, are reserved for finer-grain fences in future extensions.
/// For forward compatibility, base implementations shall ignore these
/// fields": any value of them is `fence.i`.
pub(crate) fn word(word: u32) -> Option<(Instruction, Extensions)> {
    (field::<0, 7>(word) == 0x0f && field::<12, 3>(word) == 1)
        .then_some((Instruction::Zifencei, Extension::Zifencei.set()))
}
