use super::*;
use crate::stack::handoff::*;

const AUIPC_SP_TO_RODATA: u32 = 0x0000_1117; // auipc sp, 0x1000
const AUIPC_SP: u32 = 0x0000_0117; // auipc sp, 0
const ADDI_SP_0: u32 = 0x0001_0113; // addi sp, sp, 0
const AUIPC_RA: u32 = 0x0000_0097; // auipc ra, 0
const JALR_RA_16: u32 = 0x0100_80e7; // jalr ra, 16(ra)
const NOP: u32 = 0x0000_0013;
const CSRR_T0_MHARTID: u32 = 0xf140_22f3; // csrr t0, mhartid
const BNEZ_T0_PLUS_16: u32 = 0x0002_9863; // bnez t0, +16
const SPIN: u32 = 0x0000_006f; // j .
const CSRRW_SP_MSCRATCH: u32 = 0x3401_1173; // csrrw sp, mscratch, sp
const LUI_T1_0X5000: u32 = 0x0000_5337; // lui t1, 0x5000
const LUI_T1_0X50014000: u32 = 0x5001_4337; // lui t1, 0x50014000
const ADDI_T1_MINUS_0X300: u32 = 0xd003_0313; // addi t1, t1, -0x300
const ADDI_T1_0: u32 = 0x0003_0313; // addi t1, t1, 0
const JR_T1: u32 = 0x0003_0067; // jalr zero, 0(t1)
const BEQ_TO_PLUS_8: u32 = 0x0000_0463; // beq zero, zero, +8
const SW_A0_0_SP: u32 = 0x00a1_2023; // sw a0, 0(sp)

fn code(name: &'static str, words: Vec<u32>) -> Code {
    Code {
        name,
        words,
        frame: Some(0),
    }
}

fn scan(code: Vec<Code>, entry: &str, top: u32) -> std::result::Result<(), String> {
    let bytes = executable(&code, &[]);
    let elf = oer_tools_analysis_riscv_program::rv32::executable(&bytes).unwrap();
    let address = Address::of_field("entry", elf.address(entry).unwrap()).unwrap();
    installs_stack_pointer(
        &elf,
        crate::every_decoded(),
        address,
        top,
        0,
        &mut Default::default(),
    )
}

#[test]
fn an_entry_that_installs_the_stack_pointer_before_anything_reads_it_passes() {
    scan(
        vec![code(
            "entry",
            vec![AUIPC_SP_TO_RODATA, ADDI_SP_0, SW_A0_0_SP, RET],
        )],
        "entry",
        RODATA,
    )
    .unwrap();
    // Through a call whose callee installs it.
    scan(
        vec![
            code("entry", vec![AUIPC_RA, JALR_RA_16, NOP, RET]),
            code("callee", vec![AUIPC_SP, ADDI_SP_0, RET]),
        ],
        "entry",
        TEXT + 16,
    )
    .unwrap();
}

#[test]
fn an_entry_that_uses_the_stack_first_or_installs_another_stack_is_refused() {
    for (words, expected) in [
        (
            vec![SP_DOWN_16, AUIPC_SP_TO_RODATA, ADDI_SP_0, RET],
            "sp is ",
        ),
        (
            vec![SW_A0_0_SP, AUIPC_SP_TO_RODATA, ADDI_SP_0, RET],
            "sp is ",
        ),
        (
            vec![AUIPC_SP, ADDI_SP_0, RET],
            "not set to the boot hart task stack's top",
        ),
        (
            vec![AUIPC_SP_TO_RODATA, NOP, RET],
            "not set to the boot hart task stack's top",
        ),
        // A path that returns before installing the stack pointer.
        (
            vec![BEQ_TO_PLUS_8, RET, AUIPC_SP_TO_RODATA, ADDI_SP_0, RET],
            "not a call",
        ),
    ] {
        let error = scan(vec![code("entry", words)], "entry", RODATA).unwrap_err();
        assert!(error.contains(expected), "{error}");
    }
    // An instruction that reads `sp` and writes another register; a CSR
    // access that writes `sp` and reads nothing; one that reads `sp`.
    const MV_A0_SP: u32 = 0x0001_0513; // addi a0, sp, 0
    const CSRR_SP_MHARTID: u32 = 0xf140_2173; // csrr sp, mhartid
    const CSRW_MSCRATCH_SP: u32 = 0x3401_1073; // csrw mscratch, sp
    for (first, expected) in [
        (MV_A0_SP, "sp is read at"),
        (
            CSRR_SP_MHARTID,
            "sp is written at 0x00001000 by a CSR access",
        ),
        (
            CSRW_MSCRATCH_SP,
            "sp is read at 0x00001000 by a CSR access before it is installed",
        ),
    ] {
        let error = scan(
            vec![code(
                "entry",
                vec![first, AUIPC_SP_TO_RODATA, ADDI_SP_0, RET],
            )],
            "entry",
            RODATA,
        )
        .unwrap_err();
        assert!(error.contains(expected), "{first:#010x}: {error}");
    }
    // A callee that reads the stack pointer before installing it.
    let error = scan(
        vec![
            code("entry", vec![AUIPC_RA, JALR_RA_16, NOP, RET]),
            code("callee", vec![SP_DOWN_16, AUIPC_SP, ADDI_SP_0, RET]),
        ],
        "entry",
        TEXT + 16,
    )
    .unwrap_err();
    assert!(
        error.contains("callee") && error.contains("sp is "),
        "{error}"
    );
}

/// `c.jal target` at `site`, followed by `c.nop`: the call of 16 bits the
/// linker's relaxation writes for `call`.
fn compressed_call(site: u32, target: u32) -> u32 {
    let offset = target.wrapping_sub(site);
    let bit = |from: u32, to: u32| (offset >> from & 1) << to;
    let half = 0b001 << 13
        | bit(11, 12)
        | bit(4, 11)
        | bit(9, 10)
        | bit(8, 9)
        | bit(10, 8)
        | bit(6, 7)
        | bit(7, 6)
        | bit(3, 5)
        | bit(2, 4)
        | bit(1, 3)
        | bit(5, 2)
        | 0b01;
    half | 0x0001 << 16
}

#[test]
fn a_jal_or_c_jal_call_on_the_path_is_followed_as_the_auipc_jalr_pair_is() {
    // `entry` calls `callee` at `TEXT + 16` from its first word.
    let callee = TEXT + 16;
    for call_word in [call(TEXT, callee), compressed_call(TEXT, callee)] {
        let entry = || code("entry", vec![call_word, NOP, NOP, RET]);
        scan(
            vec![entry(), code("callee", vec![AUIPC_SP, ADDI_SP_0, RET])],
            "entry",
            callee,
        )
        .unwrap();
        let error = scan(
            vec![
                entry(),
                code("callee", vec![SP_DOWN_16, AUIPC_SP, ADDI_SP_0, RET]),
            ],
            "entry",
            callee,
        )
        .unwrap_err();
        assert!(
            error.contains(&format!(
                "callee {callee:#010x} of the call at {TEXT:#010x}"
            )) && error.contains("sp is "),
            "{call_word:#010x}: {error}"
        );
    }
}

fn jump_target(words: Vec<u32>, site: u32) -> Option<u32> {
    let bytes = executable(&[code("jumper", words)], &[]);
    let elf = oer_tools_analysis_riscv_program::rv32::executable(&bytes).unwrap();
    let function = oer_tools_analysis_riscv_program::code::functions(&elf)
        .unwrap()
        .remove(0);
    constant_jump_target(&elf, crate::every_decoded(), &function, Address::new(site))
        .map(Address::get)
}

#[test]
fn a_constant_jump_names_its_target_unless_something_else_lands_on_it() {
    let words = vec![LUI_T1_0X50014000, ADDI_T1_MINUS_0X300, JR_T1];
    assert_eq!(jump_target(words, TEXT + 8), Some(0x5001_3d00));
    // A branch onto the `addi` reaches the jump without the `lui`.
    let words = vec![BEQ_TO_PLUS_8, LUI_T1_0X50014000, ADDI_T1_MINUS_0X300, JR_T1];
    assert_eq!(jump_target(words, TEXT + 12), None);
    // Only a `lui`/`addi` pair into the jump's own register is a constant.
    assert_eq!(jump_target(vec![NOP, NOP, JR_T1], TEXT + 8), None);
}

/// A stage two whose `entry` is `TEXT + 4 * words` and installs `top`
/// (the `RODATA` label) as its stack pointer.
fn stage_two(words: u32) -> Vec<u8> {
    let entry = TEXT + 4 * words;
    let pages = (RODATA as i32 - entry as i32) >> 12;
    assert_eq!(pages << 12, RODATA as i32 - entry as i32, "page aligned");
    let auipc = ((pages as u32) << 12) | (2 << 7) | 0x17;
    executable(
        &[
            code("padding", vec![NOP; words as usize]),
            code("entry", vec![auipc, ADDI_SP_0, RET]),
        ],
        &[("top", 0, 0)],
    )
}

fn bootstrap() -> Image {
    // `boot` jumps to 0x5000, outside the bootstrap image.
    image(&[code("boot", vec![LUI_T1_0X5000, ADDI_T1_0, JR_T1])], &[])
}

fn boot_bound(image: &Image) -> oer_tools_image_stack::Bound {
    let boot = image.symbol("boot").unwrap();
    image.analysis.bound_with(boot, &image.resolutions).unwrap()
}

#[test]
fn a_verified_jump_to_the_declared_entry_ends_the_bootstrap_path_and_any_other_stays_a_hole() {
    // Before: the jump is an unresolved indirect jump.
    let mut image = bootstrap();
    assert_eq!(boot_bound(&image).bytes, None);
    // A stage two whose entry is elsewhere: nothing provably goes there.
    let elsewhere = stage_two(0x2000);
    let error = image
        .end_path_at_stage_two("entry", &elsewhere, "top")
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("no jump of the bootstrap provably goes there"),
        "{error}"
    );
    assert_eq!(boot_bound(&image).bytes, None);
    // The entry the jump goes to.
    let file = stage_two(0x1000);
    let handoff = image.end_path_at_stage_two("entry", &file, "top").unwrap();
    assert_eq!(
        (handoff.entry, handoff.sites.len()),
        (Address::new(0x5000), 1)
    );
    let bound = boot_bound(&image);
    assert_eq!(
        (bound.bytes, bound.unresolved.len()),
        (Some(Offset::new(0)), 0)
    );
    assert!(handoff.render().contains("`entry`"));
}

#[test]
fn a_jump_past_an_instruction_longer_than_32_bits_names_no_target() {
    // The first byte of a 48-bit encoding (`011111`): where the next
    // instruction begins is unknown, so the `lui` after it is not read.
    let words = vec![0x0000_001f, LUI_T1_0X50014000, ADDI_T1_MINUS_0X300, JR_T1];
    assert_eq!(jump_target(words, TEXT + 12), None);
    // A refused 32-bit word has its length and is stepped over.
    let words = vec![0x0003_000b, LUI_T1_0X50014000, ADDI_T1_MINUS_0X300, JR_T1];
    assert_eq!(jump_target(words, TEXT + 12), Some(0x5001_3d00));
}

#[test]
fn a_functions_bytes_come_from_its_address_whatever_section_index_it_carries() {
    // The C5 bootstrap's shape: the section the function's index names starts
    // above the function. The bytes are still the function's own.
    let bytes = executable(
        &[code(
            "jumper",
            vec![LUI_T1_0X50014000, ADDI_T1_MINUS_0X300, JR_T1],
        )],
        &[("label", 0, 0)],
    );
    let elf = oer_tools_analysis_riscv_program::rv32::executable(&bytes).unwrap();
    let mut function = oer_tools_analysis_riscv_program::code::functions(&elf)
        .unwrap()
        .remove(0);
    let above = elf
        .sections()
        .position(|section| section.address > u64::from(function.address.get()))
        .unwrap();
    function.section = oer_tools_analysis_elf::SectionIndex::new(above);
    let code = function_code(&elf, &function).unwrap();
    assert_eq!(code.len(), 12);
    assert_eq!(code[..4], LUI_T1_0X50014000.to_le_bytes());
    assert_eq!(
        constant_jump_target(
            &elf,
            crate::every_decoded(),
            &function,
            Address::new(TEXT + 8)
        ),
        Some(Address::new(0x5001_3d00))
    );
    // An address no section holds has no bytes, without a panic.
    function.address = oer_tools_analysis_riscv_decode::Address::new(0x9000_0000);
    assert_eq!(function_code(&elf, &function), None);
}

#[test]
fn a_hart_check_before_the_installation_passes_and_a_csr_may_not_write_sp() {
    // Another hart spins; hart 0 installs the stack pointer.
    scan(
        vec![code(
            "entry",
            vec![
                CSRR_T0_MHARTID,
                BNEZ_T0_PLUS_16,
                AUIPC_SP_TO_RODATA,
                ADDI_SP_0,
                RET,
                SPIN,
            ],
        )],
        "entry",
        RODATA + 8,
    )
    .unwrap();
    let error = scan(
        vec![code("entry", vec![CSRRW_SP_MSCRATCH, RET])],
        "entry",
        RODATA,
    )
    .unwrap_err();
    assert!(error.contains("sp is "), "{error}");
}

#[test]
fn a_branch_to_the_function_s_end_leaves_it() {
    // `beq zero, zero, +8` from the first of two words lands on the end.
    let refused = scan(
        vec![code("entry", vec![BEQ_TO_PLUS_8, NOP])],
        "entry",
        RODATA,
    )
    .unwrap_err();
    assert!(refused.contains("leaves the function"), "{refused}");
}
