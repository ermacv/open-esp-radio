use super::*;
use oer_tools_analysis_riscv_decode::Offset;

/// The table, pinned: a changed row changes every registered fingerprint and
/// must be a deliberate change of this test and of the registered
/// fingerprints together.
#[test]
fn the_relocation_table_is_pinned() {
    use {Field as F, Role as R};
    let rows: Vec<(u32, &str, F, R)> = (0..=66)
        .map(|r_type| {
            let kind = kind(r_type);
            (r_type, kind.name, kind.field, kind.role)
        })
        .filter(|row| row.1 != "unknown")
        .collect();
    let expected = [
        (0, "NONE", F::None, R::Hint),
        (1, "32", F::Data(4), R::Word),
        (2, "64", F::Data(8), R::Other),
        (3, "RELATIVE", F::Data(4), R::Other),
        (4, "COPY", F::None, R::Other),
        (5, "JUMP_SLOT", F::Data(4), R::Other),
        (6, "TLS_DTPMOD32", F::Data(4), R::Other),
        (7, "TLS_DTPMOD64", F::Data(8), R::Other),
        (8, "TLS_DTPREL32", F::Data(4), R::Other),
        (9, "TLS_DTPREL64", F::Data(8), R::Other),
        (10, "TLS_TPREL32", F::Data(4), R::Other),
        (11, "TLS_TPREL64", F::Data(8), R::Other),
        (12, "TLSDESC", F::Data(4), R::Other),
        (16, "BRANCH", F::Branch, R::Branch),
        (17, "JAL", F::Jump, R::Jump),
        (18, "CALL", F::Call, R::Call),
        (19, "CALL_PLT", F::Call, R::Call),
        (20, "GOT_HI20", F::Upper, R::Other),
        (21, "TLS_GOT_HI20", F::Upper, R::Other),
        (22, "TLS_GD_HI20", F::Upper, R::Other),
        (23, "PCREL_HI20", F::Upper, R::PcRelativeHigh),
        (24, "PCREL_LO12_I", F::Immediate, R::PcRelativeLow),
        (25, "PCREL_LO12_S", F::Store, R::PcRelativeLow),
        (26, "HI20", F::Upper, R::AbsoluteHigh),
        (27, "LO12_I", F::Immediate, R::AbsoluteLow),
        (28, "LO12_S", F::Store, R::AbsoluteLow),
        (29, "TPREL_HI20", F::Upper, R::Other),
        (30, "TPREL_LO12_I", F::Immediate, R::Other),
        (31, "TPREL_LO12_S", F::Store, R::Other),
        (32, "TPREL_ADD", F::None, R::Other),
        (33, "ADD8", F::Data(1), R::Other),
        (34, "ADD16", F::Data(2), R::Other),
        (35, "ADD32", F::Data(4), R::Other),
        (36, "ADD64", F::Data(8), R::Other),
        (37, "SUB8", F::Data(1), R::Other),
        (38, "SUB16", F::Data(2), R::Other),
        (39, "SUB32", F::Data(4), R::Other),
        (40, "SUB64", F::Data(8), R::Other),
        (41, "GOT32_PCREL", F::Data(4), R::Other),
        (43, "ALIGN", F::None, R::Hint),
        (44, "RVC_BRANCH", F::CompressedBranch, R::Branch),
        (45, "RVC_JUMP", F::CompressedJump, R::Jump),
        (46, "RVC_LUI", F::CompressedUpper, R::Other),
        (47, "GPREL_I", F::Immediate, R::Other),
        (48, "GPREL_S", F::Store, R::Other),
        (49, "TPREL_I", F::Immediate, R::Other),
        (50, "TPREL_S", F::Store, R::Other),
        (51, "RELAX", F::None, R::Hint),
        (52, "SUB6", F::Low6, R::Other),
        (53, "SET6", F::Low6, R::Other),
        (54, "SET8", F::Data(1), R::Other),
        (55, "SET16", F::Data(2), R::Other),
        (56, "SET32", F::Data(4), R::Other),
        (57, "32_PCREL", F::Data(4), R::Other),
        (58, "IRELATIVE", F::Data(4), R::Other),
        (59, "PLT32", F::Data(4), R::Other),
        (60, "SET_ULEB128", F::Uleb128, R::Other),
        (61, "SUB_ULEB128", F::Uleb128, R::Other),
        (62, "TLSDESC_HI20", F::Upper, R::Other),
        (63, "TLSDESC_LOAD_LO12", F::Immediate, R::Other),
        (64, "TLSDESC_ADD_LO12", F::Immediate, R::Other),
        (65, "TLSDESC_CALL", F::None, R::Other),
    ];
    assert_eq!(rows, expected);
    assert_eq!(kind(42).field, F::Unknown);
    assert_eq!(kind(255).role, R::Other);
}

/// A relocation that may enter another function is a call or a jump of
/// either length; a conditional branch of either length only transfers.
#[test]
fn every_jump_enters_and_a_conditional_branch_only_transfers() {
    for r_type in [
        R_RISCV_CALL,
        R_RISCV_CALL_PLT,
        R_RISCV_JAL,
        R_RISCV_RVC_JUMP,
    ] {
        assert!(enters(r_type.0), "{r_type:?}");
        assert!(transfers(r_type.0), "{r_type:?}");
    }
    for r_type in [R_RISCV_BRANCH, R_RISCV_RVC_BRANCH] {
        assert!(!enters(r_type.0), "{r_type:?}");
        assert!(transfers(r_type.0), "{r_type:?}");
    }
    for r_type in [R_RISCV_32, R_RISCV_HI20, R_RISCV_RELAX] {
        assert!(!enters(r_type.0), "{r_type:?}");
        assert!(!transfers(r_type.0), "{r_type:?}");
    }
}

/// The masks, pinned per field on an all-ones location.
#[test]
fn each_field_masks_exactly_its_immediate_bits() {
    let masked = |r_type: u32, length: usize| {
        let mut bytes = vec![0xff; length];
        mask(&mut bytes, Offset::of_field("test", 0).unwrap(), r_type);
        bytes
    };
    let word = |bytes: &[u8]| u32::from_le_bytes(bytes[..4].try_into().unwrap());
    let half = |bytes: &[u8]| u16::from_le_bytes(bytes[..2].try_into().unwrap());
    assert_eq!(word(&masked(R_RISCV_HI20.0, 4)), 0x0000_0fff);
    assert_eq!(word(&masked(R_RISCV_JAL.0, 4)), 0x0000_0fff);
    assert_eq!(word(&masked(R_RISCV_LO12_I.0, 4)), 0x000f_ffff);
    assert_eq!(word(&masked(R_RISCV_LO12_S.0, 4)), 0x01ff_f07f);
    assert_eq!(word(&masked(R_RISCV_BRANCH.0, 4)), 0x01ff_f07f);
    let call = masked(R_RISCV_CALL.0, 8);
    assert_eq!((word(&call), word(&call[4..])), (0x0000_0fff, 0x000f_ffff));
    assert_eq!(half(&masked(R_RISCV_RVC_BRANCH.0, 2)), 0xe383);
    assert_eq!(half(&masked(R_RISCV_RVC_JUMP.0, 2)), 0xe003);
    assert_eq!(half(&masked(R_RISCV_RVC_LUI.0, 2)), 0xef83);
    assert_eq!(masked(R_RISCV_SET6.0, 2), [0xc0, 0xff]);
    assert_eq!(masked(R_RISCV_ADD16.0, 4), [0, 0, 0xff, 0xff]);
    assert_eq!(masked(R_RISCV_32.0, 4), [0; 4]);
    assert_eq!(masked(R_RISCV_RELAX.0, 4), [0xff; 4]);
    assert_eq!(masked(42, 4), [0; 4], "an unknown type masks its word");
    let mut leb = vec![0xff, 0xff, 0x7f, 0xff];
    mask(
        &mut leb,
        Offset::of_field("test", 0).unwrap(),
        R_RISCV_SET_ULEB128.0,
    );
    assert_eq!(leb, [0x80, 0x80, 0x00, 0xff]);
    let mut short = vec![0xff; 3];
    mask(
        &mut short,
        Offset::of_field("test", 0).unwrap(),
        R_RISCV_HI20.0,
    );
    assert_eq!(short, [0xff; 3], "a part past the end is left alone");
}

#[test]
fn the_header_flags_name_the_float_abi_and_rve() {
    let flags = header_flags(0x2 | 0x8);
    assert_eq!(flags.float_abi, FloatAbi::Single);
    assert!(flags.rve);
    assert_eq!(header_flags(0).float_abi, FloatAbi::Soft);
    assert!(!header_flags(0).rve);
}

#[test]
fn rv32_profile_requires_the_machine_class_and_byte_order() {
    use object::elf;
    use oer_tools_analysis_riscv_model::OutsideProfile;
    let of = |bits, little_endian, machine: u16| {
        profile(&oer_tools_analysis_elf::Header {
            bits,
            little_endian,
            machine,
        })
    };
    assert_eq!(of(32, true, elf::EM_RISCV.0), Ok(Rv32(())));
    for machine in [elf::EM_NONE, elf::EM_386, elf::EM_X86_64] {
        assert_eq!(of(32, true, machine.0), Err(OutsideProfile::NotRv32Object));
    }
    assert_eq!(
        of(64, true, elf::EM_RISCV.0),
        Err(OutsideProfile::NotRv32Object)
    );
    assert_eq!(
        of(32, false, elf::EM_RISCV.0),
        Err(OutsideProfile::NotRv32Object)
    );
}

/// An ELF header alone, of `kind` (`e_type`) and `machine`, in the class
/// (`wide`: ELF64) and byte order (`little`) given: no program or section
/// headers.
fn header(kind: u16, machine: u16, wide: bool, little: bool) -> Vec<u8> {
    let half = |v: u16| {
        if little {
            v.to_le_bytes()
        } else {
            v.to_be_bytes()
        }
    };
    let word = |v: u32| {
        if little {
            v.to_le_bytes()
        } else {
            v.to_be_bytes()
        }
    };
    let mut b = vec![
        0x7f,
        b'E',
        b'L',
        b'F',
        if wide { 2 } else { 1 },
        if little { 1 } else { 2 },
        1,
    ];
    b.resize(16, 0);
    b.extend(half(kind));
    b.extend(half(machine));
    b.extend(word(1));
    // e_entry, e_phoff, e_shoff: zero, a word or a doubleword each.
    b.resize(b.len() + if wide { 24 } else { 12 }, 0);
    b.extend(word(0)); // e_flags
    b.extend(half(if wide { 64 } else { 52 })); // e_ehsize
    b.extend(half(if wide { 56 } else { 32 })); // e_phentsize
    b.extend(half(0));
    b.extend(half(if wide { 64 } else { 40 })); // e_shentsize
    b.extend(half(0));
    b.extend(half(0));
    b
}

#[test]
fn only_a_static_little_endian_rv32_executable_is_an_rv32_executable() {
    use object::elf::{EM_RISCV, EM_X86_64, ET_EXEC, ET_REL};
    let (riscv, exec) = (EM_RISCV.0, ET_EXEC.0);
    // The ELF crate reads every one of these as an executable or an ELF;
    // the wrapper refuses all but RV32.
    let rv32 = header(exec, riscv, false, true);
    assert!(oer_tools_analysis_elf::Executable::read(&rv32).is_ok());
    let rv32 = executable(&rv32).unwrap();
    assert_eq!(rv32.header().machine, riscv);
    for (name, bytes) in [
        ("another machine", header(exec, EM_X86_64.0, false, true)),
        ("64-bit", header(exec, riscv, true, true)),
        ("big-endian", header(exec, riscv, false, false)),
        ("relocatable", header(ET_REL.0, riscv, false, true)),
    ] {
        assert!(
            oer_tools_analysis_elf::File::read(&bytes).is_ok(),
            "{name}: an ELF"
        );
        assert!(executable(&bytes).is_err(), "{name}");
    }
    for bytes in [
        header(exec, EM_X86_64.0, false, true),
        header(exec, riscv, true, true),
        header(exec, riscv, false, false),
    ] {
        assert!(oer_tools_analysis_elf::Executable::read(&bytes).is_ok());
        assert_eq!(
            executable(&bytes).err().map(|error| error.to_string()),
            Some("not a static little-endian RV32 executable".to_owned())
        );
    }
}
