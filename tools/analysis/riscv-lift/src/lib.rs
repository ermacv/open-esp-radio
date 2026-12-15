//! ISA-only function decoder and relocation interpretation; no I/O authority.
#![cfg_attr(
    not(test),
    expect(
        clippy::wildcard_imports,
        reason = "host tool: the rule covers the code an image reaches"
    )
)]
#![expect(
    clippy::else_if_without_else,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::cast_possible_truncation,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![cfg_attr(
    test,
    expect(
        clippy::cast_sign_loss,
        reason = "test code: a cast or a dropped result in a test loses no product's value"
    )
)]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
#![expect(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "host tool: the ban covers the code an image reaches"
)]
use oer_tools_analysis_riscv_decode::{
    Comparison, Extension, Extensions, Flow, Instruction, Link, Target, Trap,
};
use oer_tools_analysis_riscv_model::*;
use oer_tools_analysis_riscv_program::rv32::{self, Role};
/// The decoder of one file: it decodes the set the file is read by, and
/// an encoding outside it is no instruction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RiscvDecoder {
    set: Extensions,
}

impl RiscvDecoder {
    /// The decoder of a file read by `set`.
    pub const fn new(set: Extensions) -> Self {
        Self { set }
    }

    /// The set it decodes.
    pub const fn set(self) -> Extensions {
        self.set
    }

    /// The instruction at the start of `bytes` within the set, and its
    /// length in bytes.
    fn instruction(self, bytes: &[u8]) -> Option<(Instruction, usize)> {
        oer_tools_analysis_riscv_decode::decode(bytes, self.set)
            .ok()
            .map(|decoded| (decoded.instruction(), decoded.length().bytes()))
    }

    /// Whether the next instruction is an RV32I, M or A operation, of
    /// either length: a 16-bit C or Zcb form is the operation it encodes.
    /// Zicsr, Zba, Zbb, Zbs, Zcmp and floating-point forms are excluded even
    /// when they lift to supported integer operations. This classification
    /// does not imply that all semantic effects are known.
    pub fn is_base(self, bytes: &[u8]) -> bool {
        // `unimp`, a trap return and `wfi` are of no extension either: they
        // are named apart from the base.
        self.instruction(bytes)
            .is_some_and(|(instruction, _)| match instruction {
                Instruction::Unimp | Instruction::TrapReturn(_) | Instruction::Wfi => false,
                Instruction::I(_)
                | Instruction::M(_)
                | Instruction::A(_)
                | Instruction::F(_)
                | Instruction::Zicsr(_)
                | Instruction::Zba(_)
                | Instruction::Zbb(_)
                | Instruction::Zbs(_)
                | Instruction::Zcmp(_)
                | Instruction::Zifencei => matches!(
                    instruction.extension(),
                    None | Some(Extension::M | Extension::A)
                ),
            })
    }
}

impl FunctionDecoder for RiscvDecoder {
    fn unsupported_flow(&self, bytes: &[u8]) -> UnsupportedFlow {
        // ISA structure only, not CSR/privileged execution support. Zicsr:
        // https://docs.riscv.org/reference/isa/unpriv/zicsr.html
        // The trap returns and `wfi` are decoded.
        if let Ok(raw) = <[u8; 4]>::try_from(bytes) {
            let word = u32::from_le_bytes(raw);
            if (word & 0x7f) == 0x73 && matches!((word >> 12) & 7, 1 | 2 | 3 | 5 | 6 | 7) {
                return UnsupportedFlow::NonControl;
            }
            if matches!(
                word & 0x7f,
                0x03 | 0x07
                    | 0x0f
                    | 0x13
                    | 0x17
                    | 0x23
                    | 0x27
                    | 0x2f
                    | 0x33
                    | 0x37
                    | 0x43
                    | 0x47
                    | 0x4b
                    | 0x4f
                    | 0x53
            ) {
                return UnsupportedFlow::NonControl;
            }
        } else if let Ok(raw) = <[u8; 2]>::try_from(bytes) {
            let half = u16::from_le_bytes(raw);
            if half == 0 || matches!((half & 3, half >> 13), (0, _) | (2, 0..=3) | (2, 5..=7)) {
                return UnsupportedFlow::NonControl;
            }
        }
        UnsupportedFlow::Unknown
    }
    fn decode(&self, bytes: &[u8]) -> Option<DecodedOp> {
        let (instruction, width) = self.instruction(bytes)?;
        let flow = flow(instruction.flow());
        Some(DecodedOp {
            length: width as u8,
            text: instruction.to_string(),
            flow,
        })
    }
    fn reference(
        &self,
        r: &FunctionRelocation,
        all: &[FunctionRelocation],
        section: u32,
        control: &mut Work,
    ) -> Result<NormalizedReference> {
        control.checkpoint(1)?;
        let mut target = r.target.clone();
        let mut addend = r.addend;
        let mut paired = None;
        let kind = match rv32::kind(r.relocation_type).role {
            Role::Call => ReferenceKind::Call,
            Role::Jump | Role::Branch => ReferenceKind::Branch,
            Role::AbsoluteHigh | Role::AbsoluteLow | Role::PcRelativeHigh | Role::Word => {
                ReferenceKind::Address
            }
            Role::PcRelativeLow => {
                let mut found = None;
                let mut count = 0;
                if r.target.section == Some(section) && r.addend == Some(0) {
                    let start = all.partition_point(|hi| hi.offset < r.target.offset);
                    for hi in all[start..]
                        .iter()
                        .take_while(|hi| hi.offset == r.target.offset)
                    {
                        control.checkpoint(1)?;
                        if hi.offset == r.target.offset
                            && rv32::kind(hi.relocation_type).role == Role::PcRelativeHigh
                        {
                            found = Some(hi);
                            count += 1;
                        }
                    }
                }
                if count == 1 {
                    let hi = found.unwrap();
                    target = hi.target.clone();
                    addend = hi.addend;
                    paired = Some((hi.section, hi.index));
                    ReferenceKind::Address
                } else {
                    ReferenceKind::Unknown
                }
            }
            Role::Hint => ReferenceKind::Metadata,
            Role::Other => ReferenceKind::Unknown,
        };
        let known = kind != ReferenceKind::Unknown
            && (kind == ReferenceKind::Metadata
                || (addend.is_some() && target.definition != SymbolDefinition::Null));
        Ok(NormalizedReference {
            kind,
            target,
            addend,
            paired,
            known,
        })
    }
}

#[cfg(test)]
/// The decoder of a file that declares every name the decoder decodes.
fn riscv() -> RiscvDecoder {
    let Ok(oer_tools_analysis_riscv_decode::FileSet::Declared(declared)) =
        oer_tools_analysis_riscv_decode::FileSet::read(Some(
            "rv32imafc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp",
        ))
    else {
        panic!("the fixture's string declares a set");
    };
    RiscvDecoder::new(declared.set)
}

#[cfg(test)]
mod tests {
    use super::*;

    use oer_tools_analysis_riscv_decode::IntegerOp;
    use oer_tools_analysis_riscv_program::rv32::{R_RISCV_PCREL_HI20, R_RISCV_PCREL_LO12_I};
    fn relocation(offset: u64, kind: u32, target_offset: u64) -> FunctionRelocation {
        FunctionRelocation {
            section: 9,
            index: offset,
            offset,
            relocation_type: kind,
            addend: Some(0),
            target: std::sync::Arc::new(ReferenceTarget {
                binding: 1,
                definition: SymbolDefinition::Section,
                symbol: SymbolId {
                    object: ObjectId {
                        artifact: ArtifactId::of_bytes(b"fixture"),
                        location: ObjectLocation::Standalone,
                    },
                    table: SymbolTableKind::Static,
                    table_section: 8,
                    index: offset + 1,
                },
                name: b"symbol".to_vec(),
                section: Some(1),
                offset: target_offset,
                symbol_type: 0,
            }),
        }
    }
    #[test]
    fn pcrel_lo_uses_label_identity_not_adjacency_or_symbol_name() {
        let lo = relocation(24, R_RISCV_PCREL_LO12_I.0, 0);
        let mut hi = relocation(0, R_RISCV_PCREL_HI20.0, 128);
        std::sync::Arc::make_mut(&mut hi.target).name = b"actual_data".to_vec();
        hi.addend = Some(4);
        let other = relocation(20, R_RISCV_PCREL_HI20.0, 256);
        let all = [hi.clone(), other, lo.clone()];
        let r = riscv()
            .reference(&lo, &all, 1, &mut Work::new(u64::MAX))
            .unwrap();
        assert!(r.known);
        assert_eq!(r.target, hi.target);
        assert_eq!(r.addend, Some(4));
        assert_eq!(r.paired, Some((9, 0)));
        let r = riscv()
            .reference(&lo, &[hi.clone(), hi], 1, &mut Work::new(u64::MAX))
            .unwrap();
        assert!(!r.known);
    }
    #[test]
    fn compressed_andi_uses_signed_six_bit_immediates_in_display_and_lifting() {
        // Independently encode every C.ANDI register and immediate, and compare
        // with the ordinary ANDI encoding and the ISA's signed numeric value.
        for register in 8u16..16 {
            for signed in -32i32..32 {
                let bits = (signed as u16) & 63;
                let half = 0x8801 | ((register - 8) << 7) | ((bits & 31) << 2) | ((bits & 32) << 7);
                let word = ((signed as u32 & 0xfff) << 20)
                    | (u32::from(register) << 15)
                    | 0x7013
                    | (u32::from(register) << 7);
                let expected = SemanticOp::Integer {
                    op: IntegerOp::And,
                    dest: Reg::every()[usize::from(register)],
                    left: Operand::Register(Reg::every()[usize::from(register)]),
                    right: Operand::Immediate(signed as u32),
                };
                assert_eq!(riscv().lift(&half.to_le_bytes()).operation(), expected);
                assert_eq!(riscv().lift(&word.to_le_bytes()).operation(), expected);
                let compressed = riscv().decode(&half.to_le_bytes()).unwrap();
                let full = riscv().decode(&word.to_le_bytes()).unwrap();
                assert_eq!(compressed.text, full.text);
                assert_eq!(compressed.length, 2);
                assert_eq!(full.length, 4);
            }
        }
        // Ordinary ANDI has twelve immediate bits; it must not be truncated.
        for signed in [-2048i32, -33, 32, 63, 2047] {
            let word = ((signed as u32 & 0xfff) << 20) | 0x57513;
            assert!(matches!(riscv().lift(&word.to_le_bytes()).operation(),
                SemanticOp::Integer { right: Operand::Immediate(value), .. }
                if value == signed as u32));
        }
    }
    #[test]
    fn fence_i_falls_through_and_changes_nothing_of_the_model() {
        let fence_i = 0x0000_100fu32.to_le_bytes();
        let decoded = riscv().decode(&fence_i).unwrap();
        assert_eq!(decoded.flow, InstructionFlow::Next);
        assert_eq!((decoded.length, decoded.text.as_str()), (4, "fence.i"));
        assert_eq!(riscv().lift(&fence_i).operation(), SemanticOp::None);
    }
    #[test]
    fn a_trap_return_is_its_own_flow() {
        let flow = |word: u32| riscv().decode(&word.to_le_bytes()).unwrap().flow;
        // mret; sret; dret
        for word in [0x3020_0073u32, 0x1020_0073, 0x7b20_0073] {
            assert_eq!(flow(word), InstructionFlow::TrapReturn, "{word:#010x}");
        }
    }

    #[test]
    fn only_a_jump_through_a_link_register_at_zero_that_links_nothing_returns() {
        let flow = |word: u32| riscv().decode(&word.to_le_bytes()).unwrap().flow;
        // jr t0
        assert_eq!(flow(0x0002_8067), InstructionFlow::Return { base: Reg::T0 });
        // jalr zero, 4(ra); jalr ra, 0(t0); jr a5; jalr t1, 0(ra), which
        // writes a register and so does not return, though the ISA's
        // return-address-stack hints would pop for it
        for (word, base, offset, link) in [
            (0x0040_8067, 1, 4, false),
            (0x0002_80e7, 5, 0, true),
            (0x0007_8067, 15, 0, false),
            (0x0000_8367, 1, 0, false),
        ] {
            assert_eq!(
                flow(word),
                InstructionFlow::Indirect {
                    base: Reg::every()[base],
                    offset,
                    link
                },
                "{word:#x}"
            );
        }
        // c.jr ra
        assert_eq!(
            riscv().decode(&0x8082u16.to_le_bytes()).unwrap().flow,
            InstructionFlow::Return { base: Reg::RA }
        );
    }
    #[test]
    fn decoding_rejects_truncated_long_and_unsupported_encodings() {
        assert_eq!(riscv().decode(&[1, 0]).unwrap().length, 2);
        assert!(riscv().decode(&[0x13, 0, 0]).is_none());
        assert!(matches!(
            riscv().decode(&[0x6f, 1, 0x40, 0]).unwrap().flow,
            InstructionFlow::Jump { link: false, .. }
        ));
        assert!(riscv().decode(&[0xff, 0xff, 0xff, 0xff]).is_none());
        assert_eq!(
            riscv().decode(&[0x67, 0x80, 0, 0]).unwrap().flow,
            InstructionFlow::Return { base: Reg::RA }
        );
    }
}

/// The model's flow of the decoder's: a link is a call's only where it
/// writes a link register (`ra` or `t0`).
fn flow(flow: Flow) -> InstructionFlow {
    let calls = |link| matches!(link, Link::Call(_));
    match flow {
        Flow::Next => InstructionFlow::Next,
        Flow::Branch { offset, .. } => InstructionFlow::Branch {
            displacement: offset.as_i32(),
        },
        Flow::Jump {
            target: Target::Direct { offset },
            link,
        } => InstructionFlow::Jump {
            displacement: offset.as_i32(),
            link: calls(link),
        },
        Flow::Jump {
            target: Target::Indirect { base, offset },
            link,
        } => InstructionFlow::Indirect {
            base,
            offset: offset.as_i32(),
            link: calls(link),
        },
        Flow::Return { through } => InstructionFlow::Return { base: through },
        Flow::TrapReturn(_) => InstructionFlow::TrapReturn,
        Flow::Trap(Trap::Illegal) => InstructionFlow::Trap,
        Flow::Trap(Trap::EnvironmentCall | Trap::Breakpoint) => InstructionFlow::Stop,
    }
}

mod semantics;

/// The structural decoder can identify a non-control instruction even when
/// its integer effects are unsupported. Visit its continuation, with every
/// value killed by `Unsupported`, rather than silently losing an incoming
/// edge (for example a CSR access outside the file's set).
pub struct StructuralRiscvDecoder(pub RiscvDecoder);
impl FunctionDecoder for StructuralRiscvDecoder {
    fn decode(&self, bytes: &[u8]) -> Option<DecodedOp> {
        self.0.decode(bytes).or_else(|| {
            let length = oer_tools_analysis_riscv_decode::length(*bytes.first()?)
                .ok()?
                .bytes();
            (self.0.unsupported_flow(bytes.get(..length)?) == UnsupportedFlow::NonControl)
                .then_some(DecodedOp {
                    length: length as u8,
                    text: String::new(),
                    flow: InstructionFlow::Next,
                })
        })
    }
    fn reference(
        &self,
        relocation: &FunctionRelocation,
        all: &[FunctionRelocation],
        section: u32,
        control: &mut Work,
    ) -> Result<NormalizedReference> {
        self.0.reference(relocation, all, section, control)
    }
}

impl FunctionSemantics for StructuralRiscvDecoder {
    fn interrupt_wait(&self, bytes: &[u8]) -> bool {
        self.0.interrupt_wait(bytes)
    }
    fn branch(&self, bytes: &[u8]) -> Option<(Comparison, Operand, Operand)> {
        self.0.branch(bytes)
    }
    fn lift(&self, bytes: &[u8]) -> Lifted {
        self.0.lift(bytes)
    }
    fn unfollowed_reads(&self, bytes: &[u8]) -> u32 {
        self.0.unfollowed_reads(bytes)
    }
    fn value_relocation(
        &self,
        relocation: &FunctionRelocation,
        operation: SemanticOp,
    ) -> ValueRelocation {
        self.0.value_relocation(relocation, operation)
    }
}
