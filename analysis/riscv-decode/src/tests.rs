use super::*;
use crate::{EVERY_FORM, Extension, IMAC};

mod encoder;
mod golden;

fn decodes(bytes: &[u8], extensions: Extensions) -> bool {
    decode(bytes, extensions).is_ok()
}

/// The instruction and its length in bytes, or none: what these tests
/// compare.
fn decoded(bytes: &[u8], extensions: Extensions) -> Option<(Instruction, usize)> {
    decode(bytes, extensions)
        .ok()
        .map(|decoded| (decoded.instruction(), decoded.length().bytes()))
}

#[test]
fn the_extension_set_selects_the_forms() {
    // add a0, a0, a1; c.addi a0, 1; mul a0, a0, a1; lr.w a0, (a0);
    // flw fa0, 0(a0); sh1add a0, a0, a1; cm.push {ra}, -16.
    let add = 0x00b5_0533u32.to_le_bytes();
    let c_addi = 0x0505u16.to_le_bytes();
    let mul = 0x02b5_0533u32.to_le_bytes();
    let lr = 0x1005_252fu32.to_le_bytes();
    let flw = 0x0005_2507u32.to_le_bytes();
    let sh1add = 0x20b5_2533u32.to_le_bytes();
    let push = 0xb842u16.to_le_bytes();
    assert!(decodes(&add, Extensions::EMPTY));
    for bytes in [&c_addi[..], &mul, &lr, &flw, &sh1add, &push] {
        assert!(!decodes(bytes, Extensions::EMPTY), "{bytes:02x?}");
        assert!(decodes(bytes, EVERY_FORM), "{bytes:02x?}");
    }
    for bytes in [&c_addi[..], &mul, &lr] {
        assert!(decodes(bytes, IMAC));
    }
    for bytes in [&flw[..], &sh1add, &push] {
        assert!(!decodes(bytes, IMAC), "{bytes:02x?}");
    }
    // c.flwsp fa0, 0(sp) needs both F and C.
    let c_flwsp = 0x6502u16.to_le_bytes();
    assert!(!decodes(&c_flwsp, Extension::F.set()));
    assert!(!decodes(&c_flwsp, Extension::C.set()));
    assert!(decodes(
        &c_flwsp,
        Extension::F.set().union(Extension::C.set())
    ));
}

#[test]
fn compressed_zcb_arithmetic_needs_its_base_extensions() {
    let zcb = Extension::C.set().union(Extension::Zcb.set());
    // c.zext.b s0 and c.not a2 need only Zcb; c.sext.b s1 and c.zext.h a0
    // need Zbb; c.mul a3, a4 needs M.
    assert!(decodes(&0x9c61u16.to_le_bytes(), zcb));
    assert!(decodes(&0x9e75u16.to_le_bytes(), zcb));
    for (half, needs) in [
        (0x9ce5u16, Extension::Zbb.set()),
        (0x9d69, Extension::Zbb.set()),
        (0x9ed9, Extension::M.set()),
    ] {
        assert!(!decodes(&half.to_le_bytes(), zcb), "{half:#06x}");
        assert!(
            decodes(&half.to_le_bytes(), zcb.union(needs)),
            "{half:#06x}"
        );
    }
    // Their 32-bit counterparts need no C: zext.h a0, a1 is Zbb alone.
    assert!(decodes(&0x0805_c533u32.to_le_bytes(), Extension::Zbb.set()));
}

#[test]
fn compressed_andi_has_the_signed_six_bit_immediate() {
    // Independently encode every C.ANDI register and immediate and compare
    // with the ordinary ANDI encoding.
    for register in 8u16..16 {
        for signed in -32i32..32 {
            let [low, ..] = signed.to_le_bytes();
            let bits = u16::from(low) & 63;
            let half = 0x8801 | ((register - 8) << 7) | ((bits & 31) << 2) | ((bits & 32) << 7);
            let word = ((signed as u32 & 0xfff) << 20)
                | (u32::from(register) << 15)
                | 0x7013
                | (u32::from(register) << 7);
            let (compressed, two) = decoded(&half.to_le_bytes(), EVERY_FORM).unwrap();
            let (full, four) = decoded(&word.to_le_bytes(), EVERY_FORM).unwrap();
            assert_eq!(compressed, full);
            assert_eq!((two, four), (2, 4));
            let Instruction::I(Base::Andi { imm, .. }) = compressed else {
                panic!("{compressed:?}");
            };
            assert_eq!(imm.as_i32(), signed);
        }
    }
}

#[test]
fn a_zcb_form_needs_zcb_whatever_it_decodes_to() {
    // Every other extension, C among them: only Zcb is missing.
    let without = IMAC
        .union(Extension::F.set())
        .union(Extension::Zicsr.set())
        .union(Extension::Zba.set())
        .union(Extension::Zbb.set())
        .union(Extension::Zbs.set())
        .union(Extension::Zcmp.set());
    // c.zext.b, c.sext.b, c.zext.h, c.sext.h, c.not, c.mul, c.lbu, c.lhu,
    // c.lh, c.sb, c.sh (LLVM's encodings).
    for half in [
        0x9c61u16, 0x9ce5, 0x9d69, 0x9ded, 0x9e75, 0x9ed9, 0x81e8, 0x8430, 0x87d4, 0x88d8, 0x8d3c,
    ] {
        let bytes = half.to_le_bytes();
        assert_eq!(decoded(&bytes, without), None, "{half:#06x}");
        assert!(
            decodes(&bytes, without.union(Extension::Zcb.set())),
            "{half:#06x}"
        );
    }
    // The base C form that decodes to the same kind of instruction keeps
    // C's set: c.andi s0, -1 is an `andi` too.
    assert!(matches!(
        decoded(&0x987du16.to_le_bytes(), Extension::C.set()),
        Some((Instruction::I(Base::Andi { .. }), 2))
    ));
}

/// Every extension this crate decodes but `missing`.
fn all_but(missing: Extensions) -> Extensions {
    [
        Extension::M.set(),
        Extension::A.set(),
        Extension::F.set(),
        Extension::C.set(),
        Extension::Zba.set(),
        Extension::Zbb.set(),
        Extension::Zbs.set(),
        Extension::Zcb.set(),
        Extension::Zcmp.set(),
        Extension::Zicsr.set(),
        Extension::Zifencei.set(),
    ]
    .into_iter()
    .filter(|single| *single != missing)
    .fold(Extensions::EMPTY, Extensions::union)
}

/// Each form is refused under every other extension and taken with its
/// own: a form named as another extension's is caught either way.
fn needs_only(missing: Extensions, forms: &[&[u8]]) {
    for bytes in forms {
        assert!(
            matches!(
                decode(bytes, all_but(missing)),
                Err(Undecoded::NotSelected { needs, .. }) if needs.includes(missing)
            ),
            "{bytes:02x?}"
        );
        assert!(
            decodes(bytes, all_but(missing).union(missing)),
            "{bytes:02x?}"
        );
    }
}

#[test]
fn a_zba_form_needs_zba() {
    // sh1add, sh2add, sh3add a0, a1, a2 (LLVM's encodings).
    needs_only(
        Extension::Zba.set(),
        &[
            &0x20c5_a533u32.to_le_bytes(),
            &0x20c5_c533u32.to_le_bytes(),
            &0x20c5_e533u32.to_le_bytes(),
        ],
    );
}

#[test]
fn fence_i_needs_zifencei_and_takes_any_value_of_its_reserved_fields() {
    // `fence.i` (LLVM's encoding), then with imm, rs1 and rd all set: base
    // implementations ignore those fields.
    let plain = 0x0000_100fu32.to_le_bytes();
    // imm, rs1 and rd all ones; funct3 001; MISC-MEM.
    let reserved = 0xffff_9f8fu32;
    needs_only(
        Extension::Zifencei.set(),
        &[&plain, &reserved.to_le_bytes()],
    );
    for bytes in [plain, reserved.to_le_bytes()] {
        let (instruction, length) = decoded(&bytes, EVERY_FORM).unwrap();
        assert_eq!((instruction, length), (Instruction::Zifencei, 4));
        assert_eq!(instruction.to_string(), "fence.i");
        assert_eq!(instruction.writes(), Registers::NONE);
        assert_eq!(instruction.memory(), Memory::None);
    }
    // FENCE (funct3 000) stays the base's.
    assert!(matches!(
        decoded(&0x0ff0_000fu32.to_le_bytes(), EVERY_FORM),
        Some((Instruction::I(Base::Fence { .. }), 4))
    ));
}

#[test]
fn a_zbs_form_needs_zbs() {
    // bset, bclr, binv, bext a0, a1, a2; bseti, bclri, binvi, bexti
    // a0, a1, 3 (LLVM's encodings).
    needs_only(
        Extension::Zbs.set(),
        &[
            &0x28c5_9533u32.to_le_bytes(),
            &0x48c5_9533u32.to_le_bytes(),
            &0x68c5_9533u32.to_le_bytes(),
            &0x48c5_d533u32.to_le_bytes(),
            &0x2835_9513u32.to_le_bytes(),
            &0x4835_9513u32.to_le_bytes(),
            &0x6835_9513u32.to_le_bytes(),
            &0x4835_d513u32.to_le_bytes(),
        ],
    );
}

#[test]
fn a_zcmp_form_needs_zcmp() {
    // cm.push {ra}, -16; cm.pop {ra, s0}, 16; cm.popret {ra, s0-s1}, 32;
    // cm.popretz {ra, s0-s2}, 16; cm.mvsa01 s1, s0; cm.mva01s s2, s7
    // (LLVM's encodings).
    needs_only(
        Extension::Zcmp.set(),
        &[
            &0xb842u16.to_le_bytes(),
            &0xba52u16.to_le_bytes(),
            &0xbe66u16.to_le_bytes(),
            &0xbc72u16.to_le_bytes(),
            &0xaca2u16.to_le_bytes(),
            &0xad7eu16.to_le_bytes(),
        ],
    );
}

#[test]
fn truncated_and_long_encodings_do_not_decode() {
    assert_eq!(decoded(&[1, 0], EVERY_FORM).unwrap().1, 2);
    assert!(decoded(&[1], EVERY_FORM).is_none());
    assert!(decoded(&[0x13, 0, 0], EVERY_FORM).is_none());
    assert!(decoded(&[0xff, 0xff, 0xff, 0xff], EVERY_FORM).is_none());
}

#[test]
fn reserved_compressed_stack_adjustment_does_not_decode() {
    // C.ADDI16SP with nzimm = 0 is reserved; c.addi16sp sp, 16 and the
    // c.addi sp, 0 HINT are instructions.
    assert!(decoded(&0x6101u16.to_le_bytes(), EVERY_FORM).is_none());
    assert!(decoded(&0x6141u16.to_le_bytes(), EVERY_FORM).is_some());
    assert!(decoded(&0x0101u16.to_le_bytes(), EVERY_FORM).is_some());
}

#[test]
fn zicsr_accesses_decode_with_their_csr_and_source() {
    // LLVM's encodings of csrrs a3, mhartid, zero; csrrw zero, mscratch, sp;
    // csrrci a0, mstatus, 8; csrrc t0, 0x7e1, a1.
    let forms: [(u32, &str); 4] = [
        (0xf140_26f3, "csrrs a3, 0xf14, zero"),
        (0x3401_1073, "csrrw zero, 0x340, sp"),
        (0x3004_7573, "csrrci a0, 0x300, 8"),
        (0x7e15_b2f3, "csrrc t0, 0x7e1, a1"),
    ];
    for (word, text) in forms {
        let bytes = word.to_le_bytes();
        let (instruction, width) = decoded(&bytes, EVERY_FORM).unwrap();
        assert_eq!((instruction.to_string().as_str(), width), (text, 4));
        assert!(!decodes(&bytes, IMAC));
    }
    assert_eq!(
        decoded(&0x3401_1073u32.to_le_bytes(), Extension::Zicsr.set())
            .unwrap()
            .0,
        Instruction::Zicsr(Csr {
            op: CsrOp::Write,
            dest: Reg::ZERO,
            source: Operand::Register(Reg::SP),
            csr: 0x340,
        })
    );
    // `wfi` is no CSR access: it is its own instruction.
    assert_eq!(
        decoded(&0x1050_0073u32.to_le_bytes(), EVERY_FORM).map(|(instruction, _)| instruction),
        Some(Instruction::Wfi)
    );
}

#[test]
fn the_trap_returns_decode_with_no_extension_and_write_nothing() {
    for (word, trap_return, text) in [
        (0x3020_0073u32, TrapReturn::Machine, "mret"),
        (0x1020_0073, TrapReturn::Supervisor, "sret"),
        (0x7b20_0073, TrapReturn::Debug, "dret"),
    ] {
        let decoded = decode(&word.to_le_bytes(), Extensions::EMPTY).expect("a trap return");
        assert_eq!(decoded.instruction(), Instruction::TrapReturn(trap_return));
        assert_eq!(decoded.length(), Length::Bits32);
        assert_eq!(decoded.instruction().writes(), Registers::NONE);
        assert_eq!(decoded.instruction().memory(), Memory::None);
        assert_eq!(decoded.instruction().to_string(), text);
    }
    // Only the exact words: `mret` with a nonzero `rd` is no trap return.
    assert!(!decodes(&0x3020_00f3u32.to_le_bytes(), EVERY_FORM));
}

#[test]
fn wfi_decodes_with_no_extension_goes_on_and_touches_nothing() {
    let decoded = decode(&0x1050_0073u32.to_le_bytes(), Extensions::EMPTY).expect("wfi");
    let instruction = decoded.instruction();
    assert_eq!(instruction, Instruction::Wfi);
    assert_eq!(decoded.length(), Length::Bits32);
    assert_eq!(instruction.flow(), Flow::Next);
    assert_eq!(instruction.extension(), None);
    assert_eq!(instruction.reads(), Registers::NONE);
    assert_eq!(instruction.writes(), Registers::NONE);
    assert_eq!(instruction.memory(), Memory::None);
    assert_eq!(instruction.value(), Value::None);
    assert_eq!(instruction.csr(), None);
    assert_eq!(instruction.fence(), None);
    assert_eq!(instruction.to_string(), "wfi");
    // Only the exact word: `wfi` with a nonzero `rd` or `rs1` is none.
    assert!(!decodes(&0x1050_00f3u32.to_le_bytes(), EVERY_FORM));
    assert!(!decodes(&0x1058_0073u32.to_le_bytes(), EVERY_FORM));
}

#[test]
fn illegal_instruction_traps_have_their_own_instruction() {
    assert_eq!(
        decoded(&[0, 0], Extension::C.set()),
        Some((Instruction::Unimp, 2))
    );
    assert_eq!(decoded(&[0, 0], Extensions::EMPTY), None);
    assert_eq!(
        decoded(&0xc000_1073u32.to_le_bytes(), Extensions::EMPTY),
        Some((Instruction::Unimp, 4))
    );
    assert!(matches!(
        decoded(&[1, 0], Extension::C.set()),
        Some((Instruction::I(_), 2))
    ));
    // Nearby CSR reads and writes keep their original meaning.
    assert!(matches!(
        decoded(&0xc000_2073u32.to_le_bytes(), EVERY_FORM),
        Some((Instruction::Zicsr(_), 4))
    ));
}

#[test]
fn an_immediate_shift_s_amount_is_rv32_s() {
    let amount = |value| ShiftAmount::new(value).expect("RV32 shifts by it");
    assert_eq!(ShiftAmount::new(31).map(ShiftAmount::get), Some(31));
    assert_eq!(ShiftAmount::new(32), None);
    let (a0, all) = (Reg::A0, EVERY_FORM);
    for (bytes, expected) in [
        (
            0x01f5_1513_u32.to_le_bytes().to_vec(),
            Base::Slli {
                shamt: amount(31),
                dest: a0,
                src1: a0,
            },
        ),
        (
            0x01f5_5513_u32.to_le_bytes().to_vec(),
            Base::Srli {
                shamt: amount(31),
                dest: a0,
                src1: a0,
            },
        ),
        (
            0x41f5_5513_u32.to_le_bytes().to_vec(),
            Base::Srai {
                shamt: amount(31),
                dest: a0,
                src1: a0,
            },
        ),
        // c.slli a0, 31 (CI: funct3 000, shamt[5] 0, rd a0, shamt[4:0] 31).
        (
            0x057e_u16.to_le_bytes().to_vec(),
            Base::Slli {
                shamt: amount(31),
                dest: a0,
                src1: a0,
            },
        ),
    ] {
        assert_eq!(
            decoded(&bytes, all),
            Some((Instruction::I(expected), bytes.len())),
            "{bytes:02x?}"
        );
    }
    // The same forms by 32: RV64's, no RV32 instruction.
    for bytes in [
        0x0205_1513_u32.to_le_bytes().to_vec(),
        0x0205_5513_u32.to_le_bytes().to_vec(),
        0x4205_5513_u32.to_le_bytes().to_vec(),
        0x157e_u16.to_le_bytes().to_vec(),
    ] {
        assert_eq!(decoded(&bytes, all), None, "{bytes:02x?}");
    }
}

#[test]
fn an_instruction_s_length_is_the_offset_of_the_next_one() {
    use oer_portable_values_address_space::{Address, Image, Offset};
    assert_eq!(Offset::from(Length::Bits16), Offset::new(2));
    assert_eq!(Offset::from(Length::Bits32), Offset::WORD);
    // A walk over four instructions: their offsets agree with their bytes.
    let start = Address::<Image>::new(0x100);
    let mut at = start;
    for length in [
        Length::Bits32,
        Length::Bits16,
        Length::Bits16,
        Length::Bits32,
    ] {
        assert_eq!(
            usize::try_from(Offset::from(length).get()).ok(),
            Some(length.bytes())
        );
        at = at.checked_add(Offset::from(length)).unwrap();
    }
    assert_eq!(at.checked_sub(start).map(Offset::get), Some(12));
}

#[test]
fn a_length_is_read_from_the_low_bits_alone() {
    // Every low byte, against the figure's three rows: `aa` != `11`;
    // `bbb11` with `bbb` != `111`; `11111`.
    for low in 0..=u8::MAX {
        let expected = match low & 0x1f {
            0x1f => Err(LongerThan32Bits),
            bits if bits & 3 == 3 => Ok(Length::Bits32),
            _ => Ok(Length::Bits16),
        };
        assert_eq!(length(low), expected, "{low:#04x}");
    }
    // A 48-bit (`011111`) and a 64-bit (`0111111`) first byte are refused,
    // and a refused 32-bit word still has its length.
    assert_eq!(length(0x1f), Err(LongerThan32Bits));
    assert_eq!(length(0x3f), Err(LongerThan32Bits));
    assert_eq!(length(0x0b).map(Length::bytes), Ok(4));
    assert_eq!(length(0x01).map(Length::bytes), Ok(2));
}

#[test]
fn a_set_or_a_clear_by_zero_does_not_write_its_csr() {
    let writes = |word: u32| match decoded(&word.to_le_bytes(), EVERY_FORM) {
        Some((Instruction::Zicsr(access), 4)) => access.writes_csr(),
        other => panic!("{word:#010x} decodes to {other:?}"),
    };
    // csrrw zero, mscratch, sp: a write whose old value nobody takes.
    assert!(writes(0x3401_1073));
    // csrrwi a0, mstatus, 0: a write of zero is a write.
    assert!(writes(0x3000_5573));
    // csrrs a3, mhartid, zero and csrrc a0, mstatus, zero: reads.
    assert!(!writes(0xf140_26f3));
    assert!(!writes(0x3000_3573));
    // csrrsi a0, mstatus, 0 and csrrci a0, mstatus, 0: reads.
    assert!(!writes(0x3000_6573));
    assert!(!writes(0x3000_7573));
    // csrrs zero, mstatus, a0; csrrci a0, mstatus, 8: writes.
    assert!(writes(0x3005_2073));
    assert!(writes(0x3004_7573));
}

#[test]
fn every_zicsr_encoding_is_a_csr_access_but_unimp() {
    // The scan of masks reports every mask write because no Zicsr encoding
    // is refused: every CSR number, funct3 1 to 3 and 5 to 7, and registers
    // at their edges, decode as the access they encode. The one exception
    // is `csrrw x0, cycle, x0`, the defined illegal instruction.
    const UNIMP: u32 = 0xc000_1073;
    for csr in 0..4096_u16 {
        for funct3 in [1_u32, 2, 3, 5, 6, 7] {
            for dest in [0_u8, 1, 10, 31] {
                for left in [0_u8, 1, 10, 31] {
                    let word = u32::from(csr) << 20
                        | u32::from(left) << 15
                        | funct3 << 12
                        | u32::from(dest) << 7
                        | 0x73;
                    let decoded = decoded(&word.to_le_bytes(), EVERY_FORM);
                    if word == UNIMP {
                        assert_eq!(decoded, Some((Instruction::Unimp, 4)));
                        continue;
                    }
                    let op = match funct3 & 3 {
                        1 => CsrOp::Write,
                        2 => CsrOp::Set,
                        _ => CsrOp::Clear,
                    };
                    let source = if funct3 & 4 == 0 {
                        Operand::Register(Reg::x(left))
                    } else {
                        Operand::Immediate(u32::from(left))
                    };
                    assert_eq!(
                        decoded,
                        Some((
                            Instruction::Zicsr(Csr {
                                op,
                                dest: Reg::x(dest),
                                source,
                                csr,
                            }),
                            4
                        )),
                        "{word:#010x}"
                    );
                }
            }
        }
    }
}

#[test]
fn what_is_not_decoded_says_why_and_its_length_where_the_encoding_gives_one() {
    // Nothing: no length. Three bytes of a 32-bit `addi`: truncated, of
    // the length its first byte gives.
    assert_eq!(decode(&[], EVERY_FORM), Err(Undecoded::Empty));
    assert_eq!(
        decode(&[0x13, 0, 0], EVERY_FORM),
        Err(Undecoded::Truncated {
            length: Length::Bits32
        })
    );
    // A 48-bit first byte (`011111`).
    assert_eq!(
        decode(&[0x1f, 0, 0, 0, 0, 0], EVERY_FORM),
        Err(Undecoded::LongerThan32Bits)
    );
    // `sfence.vma` and the reserved `c.addi16sp sp, 0`: outside, of their
    // length.
    assert_eq!(
        decode(&0x1200_0073u32.to_le_bytes(), EVERY_FORM),
        Err(Undecoded::Outside {
            length: Length::Bits32
        })
    );
    assert_eq!(
        decode(&0x6101u16.to_le_bytes(), EVERY_FORM),
        Err(Undecoded::Outside {
            length: Length::Bits16
        })
    );
    // `c.addi a0, 1` and `mul a0, a0, a1` outside the base alone: what they
    // need, beside their length.
    assert_eq!(
        decode(&0x0505u16.to_le_bytes(), Extensions::EMPTY),
        Err(Undecoded::NotSelected {
            length: Length::Bits16,
            needs: Extension::C.set()
        })
    );
    assert_eq!(
        decode(&0x02b5_0533u32.to_le_bytes(), Extensions::EMPTY),
        Err(Undecoded::NotSelected {
            length: Length::Bits32,
            needs: Extension::M.set()
        })
    );
    assert_eq!(Undecoded::Empty.length(), None);
    assert_eq!(
        Undecoded::Truncated {
            length: Length::Bits32
        }
        .length(),
        Some(Length::Bits32)
    );
    assert_eq!(Undecoded::LongerThan32Bits.length(), None);
    assert_eq!(
        Undecoded::Outside {
            length: Length::Bits16
        }
        .length(),
        Some(Length::Bits16)
    );
    assert_eq!(
        Undecoded::NotSelected {
            length: Length::Bits32,
            needs: Extension::M.set()
        }
        .length(),
        Some(Length::Bits32)
    );
}

#[test]
fn what_an_encoding_needs_is_its_own_set_never_the_caller_s() {
    // `mul a0, a0, a1` under a set with C and A but no M: it needs M alone.
    assert_eq!(
        decode(
            &0x02b5_0533u32.to_le_bytes(),
            Extension::C.set().union(Extension::A.set())
        ),
        Err(Undecoded::NotSelected {
            length: Length::Bits32,
            needs: Extension::M.set()
        })
    );
    // `c.addi a0, 1` under M and A: C alone.
    assert_eq!(
        decode(
            &0x0505u16.to_le_bytes(),
            Extension::M.set().union(Extension::A.set())
        ),
        Err(Undecoded::NotSelected {
            length: Length::Bits16,
            needs: Extension::C.set()
        })
    );
    // Zcb's `c.mul a0, a1` under IMAC, which lacks Zcb: C, Zcb and M,
    // and nothing of A the caller has.
    assert_eq!(
        decode(&0x9d4du16.to_le_bytes(), IMAC),
        Err(Undecoded::NotSelected {
            length: Length::Bits16,
            needs: Extension::C
                .set()
                .union(Extension::Zcb.set())
                .union(Extension::M.set())
        })
    );
}

#[test]
fn a_register_is_one_of_32_made_from_its_field() {
    assert_eq!(
        Reg::every().map(Reg::number),
        core::array::from_fn(|number| u8::try_from(number).unwrap())
    );
    assert_eq!(
        [Reg::ZERO, Reg::RA, Reg::SP, Reg::T0, Reg::A0, Reg::A1].map(Reg::get),
        [0, 1, 2, 5, 10, 11]
    );
    assert_eq!(Reg::constant::<31>().number(), 31);
    // A five-bit field at its place, whatever the bits around it.
    assert_eq!(Reg::field::<7>(0xffff_f7ff).number(), 0b01111);
    assert_eq!(FReg::field::<27>(0xf800_0000).number(), 31);
    // A three-bit field names x8 to x15, of either file.
    assert_eq!(Reg::prime::<2>(0).number(), 8);
    assert_eq!(FReg::prime::<7>(0b111 << 7).number(), 15);
}

#[test]
fn a_table_jump_is_named_only_in_a_set_with_zcmt() {
    // `cm.jt 0`, `cm.jalt 32` and `cm.jalt 255`.
    let jumps = [
        (0xa002_u16, 0, false),
        (0xa082, 32, true),
        (0xa3fe, 255, true),
    ];
    let zcmt = EVERY_FORM.union(Extension::Zcmt.set());
    for (half, index, links) in jumps {
        let bytes = half.to_le_bytes();
        let refusal = decode(&bytes, zcmt).unwrap_err();
        assert_eq!(
            refusal,
            Undecoded::TableJump(TableJump { index }),
            "{half:#06x}"
        );
        assert_eq!(refusal.length(), Some(Length::Bits16));
        if let Undecoded::TableJump(jump) = refusal {
            assert_eq!(jump.links(), links);
        }
        // Without Zcmt, or without C, the bits are what they were.
        for set in [EVERY_FORM, Extension::Zcmt.set(), Extensions::EMPTY] {
            assert_eq!(
                decode(&bytes, set),
                Err(Undecoded::Outside {
                    length: Length::Bits16
                }),
                "{half:#06x} in {set:?}"
            );
        }
    }
    // Zcmp's forms beside it decode as before: `cm.push {ra}, -16`.
    assert!(decode(&0xb842_u16.to_le_bytes(), zcmt).is_ok());
}

/// A `jalr` returns only through a link register (`ra`, `t0`) at offset 0
/// writing nothing; every other one is a jump through its base, linking
/// what it writes.
#[test]
fn a_jalr_returns_only_through_a_link_register_at_zero_writing_nothing() {
    let (t1, a0, a1) = (Reg::constant::<6>(), Reg::A0, Reg::A1);
    let flow = |base, dest, offset: i32| {
        Base::Jalr {
            offset: Imm::new_i32(offset),
            base,
            dest,
        }
        .flow()
    };
    let jump = |base, offset: i32, link| Flow::Jump {
        target: Target::Indirect {
            base,
            offset: Imm::new_i32(offset),
        },
        link,
    };
    assert_eq!(
        flow(Reg::RA, Reg::ZERO, 0),
        Flow::Return { through: Reg::RA }
    );
    assert_eq!(
        flow(Reg::T0, Reg::ZERO, 0),
        Flow::Return { through: Reg::T0 }
    );
    assert_eq!(flow(Reg::T0, Reg::ZERO, 4), jump(Reg::T0, 4, Link::Nothing));
    assert_eq!(flow(t1, Reg::ZERO, 0), jump(t1, 0, Link::Nothing));
    assert_eq!(flow(a1, Reg::ZERO, 0), jump(a1, 0, Link::Nothing));
    assert_eq!(flow(a0, Reg::RA, 0), jump(a0, 0, Link::Call(Reg::RA)));
    assert_eq!(
        flow(Reg::T0, Reg::T0, 0),
        jump(Reg::T0, 0, Link::Call(Reg::T0))
    );
    // Through `ra` at 0, writing `a0`: a jump, not a return.
    assert_eq!(flow(Reg::RA, a0, 0), jump(Reg::RA, 0, Link::Register(a0)));
}

/// Every other form's flow: branches with their comparison, `jal` with its
/// link, the stack's returning pops, the traps and the trap returns.
#[test]
fn each_form_answers_where_control_goes() {
    let at = |word: u32| {
        decode(&word.to_le_bytes(), EVERY_FORM)
            .unwrap()
            .instruction()
            .flow()
    };
    let half = |half: u16| {
        decode(&half.to_le_bytes(), EVERY_FORM)
            .unwrap()
            .instruction()
            .flow()
    };
    // bltu a1, a0, -8
    assert_eq!(
        at(0xfea5_ece3),
        Flow::Branch {
            comparison: Comparison::LessUnsigned,
            left: Reg::A1,
            right: Reg::A0,
            offset: Imm::new_i32(-8),
        }
    );
    // jal ra, 16; j 16
    assert_eq!(
        at(0x0100_00ef),
        Flow::Jump {
            target: Target::Direct {
                offset: Imm::new_i32(16)
            },
            link: Link::Call(Reg::RA),
        }
    );
    assert_eq!(
        at(0x0100_006f),
        Flow::Jump {
            target: Target::Direct {
                offset: Imm::new_i32(16)
            },
            link: Link::Nothing,
        }
    );
    // cm.popret {ra}, 16; cm.pop {ra}, 16
    assert_eq!(half(0xbe42), Flow::Return { through: Reg::RA });
    assert_eq!(half(0xba42), Flow::Next);
    assert_eq!(at(0x0000_0073), Flow::Trap(Trap::EnvironmentCall));
    assert_eq!(at(0x0010_0073), Flow::Trap(Trap::Breakpoint));
    assert_eq!(half(0), Flow::Trap(Trap::Illegal));
    assert_eq!(at(0x3020_0073), Flow::TrapReturn(TrapReturn::Machine));
    // add a0, a1, a2
    assert_eq!(at(0x00c5_8533), Flow::Next);
}

/// What each form reads: its sources, never `x0`; an immediate reads none.
#[test]
fn each_form_answers_what_it_reads() {
    let reads = |bytes: &[u8]| decode(bytes, EVERY_FORM).unwrap().instruction().reads();
    let x = |n: usize| Register::Integer(Reg::every()[n]);
    let f = |n: usize| Register::Float(FReg::every()[n]);
    let set = |registers: &[Register]| {
        registers.iter().fold(Registers::NONE, |set, &register| {
            set.union(Registers::of(register))
        })
    };
    for (word, read) in [
        // add a0, a1, a2; addi a0, a1, 5; sw a2, 8(a1); lw a0, 8(a1)
        (0x00c5_8533_u32, set(&[x(11), x(12)])),
        (0x0055_8513, set(&[x(11)])),
        (0x00c5_a423, set(&[x(11), x(12)])),
        (0x0085_a503, set(&[x(11)])),
        // jal ra, 16; lui a0, 1; addi a0, zero, 1 (`li`: `x0` is no read)
        (0x0100_00ef, Registers::NONE),
        (0x0000_1537, Registers::NONE),
        (0x0010_0513, Registers::NONE),
        // bltu a1, a0, -8; jalr ra, 0(a5)
        (0xfea5_ece3, set(&[x(10), x(11)])),
        (0x0007_80e7, set(&[x(15)])),
        // mul a0, a1, a2; lr.w a0, (a1); amoadd.w a0, a2, (a1)
        (0x02c5_8533, set(&[x(11), x(12)])),
        (0x1005_a52f, set(&[x(11)])),
        (0x00c5_a52f, set(&[x(11), x(12)])),
        // flw fa0, 0(a1); fsw fa0, 0(a1); fadd.s fa0, fa1, fa2
        (0x0005_a507, set(&[x(11)])),
        (0x00a5_a027, set(&[x(11), f(10)])),
        (0x00c5_f553, set(&[f(11), f(12)])),
        // csrrw a0, mscratch, a1; csrrwi a0, mscratch, 5
        (0x3405_9573, set(&[x(11)])),
        (0x3402_d573, Registers::NONE),
        // sh2add a0, a1, a2; clz a0, a1 (unary: no right)
        (0x20c5_c533, set(&[x(11), x(12)])),
        (0x6005_9513, set(&[x(11)])),
    ] {
        assert_eq!(reads(&word.to_le_bytes()), read, "{word:#010x}");
    }
    // cm.push {ra, s0}, -16: the list and `sp`; cm.pop {ra}, 16: `sp`;
    // cm.mvsa01 s0, s1: `a0`, `a1`; cm.mva01s s0, s1: `s0`, `s1`.
    for (half, read) in [
        (0xb852_u16, set(&[x(1), x(2), x(8)])),
        (0xba42, set(&[x(2)])),
        (0xac26, set(&[x(10), x(11)])),
        (0xac66, set(&[x(8), x(9)])),
    ] {
        assert_eq!(reads(&half.to_le_bytes()), read, "{half:#06x}");
    }
}

/// A CSR access answers its access; any other form none.
#[test]
fn only_a_csr_access_answers_one() {
    let csr = |word: u32| {
        decode(&word.to_le_bytes(), EVERY_FORM)
            .unwrap()
            .instruction()
            .csr()
    };
    // csrrw a0, mscratch, a1
    let access = csr(0x3405_9573).unwrap();
    assert_eq!(
        (access.op, access.csr, access.dest),
        (CsrOp::Write, 0x340, Reg::A0)
    );
    // add a0, a1, a2
    assert_eq!(csr(0x00c5_8533), None);
}
