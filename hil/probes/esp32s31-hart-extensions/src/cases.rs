//! The cases' machine code and the probe's own trap handler.
//!
//! Every case is an assembly function of the C ABI. It saves `ra` and
//! `s0`–`s11` in its own frame, then `ext_enter` installs the probe's trap
//! handler: `mscratch` points at `EXT_AREA`, `mtvec` at `ext_trap` (CLIC
//! mode kept) and `mtvt` at `ext_vectors`, every entry of which is
//! `ext_trap`, so that an exception and any interrupt, vectored or not, end
//! there. The case runs its instruction; `ext_leave` puts back the three
//! CSRs and the saved registers and returns the value in `a0` and 0 in
//! `a1`. An exception records `mcause`, `mepc` and `mtval`, resumes at
//! `ext_recover`, which takes `sp` back from `EXT_AREA` (and `jvt` when the
//! Zcmt case had changed it), and returns 0 and 1. An interrupt is counted
//! and ends the case as an exception does, `mstatus.MPIE` cleared so that
//! `ext_recover` runs with `MIE` clear and the line does not enter again.
//!
//! A case runs between `ext_mask` (clears `MIE`, keeps the old `mstatus`)
//! and `ext_unmask` (sets `MIE` again when it was set): the runtime's
//! handlers never see the probe's vectors, and a line the probe raises is
//! lowered before `MIE` returns. The extensions are named for the cases
//! alone (`.option arch`); the image is built for the pinned target.
//!
//! `EXT_AREA` words: 0 the case's `sp`, 4 `mstatus` at `ext_mask`, 8
//! `mtvec`, 12 `mtvt`, 16 `mscratch`, 20 the handler's `t1`, 24 `mcause`,
//! 28 `mepc`, 32 `mtval`, 36 interrupts taken, 40 whether `jvt` was
//! changed, 44 `jvt` before the change.
//!
//! Only hart 1 runs the cases: `EXT_AREA` and the CSRs are its own.

use oer_hil_services_hart_extensions::{
    CALLEE_A0, Case, End, JALT_MARK, JT_MARK, LBU_WORD, MSTATUS_MIE, RA_MARK, Record, S0_MARK,
    S1_MARK, S2_MARK,
};

core::arch::global_asm!(
    r#"
    .option push
    .option arch, +zba, +zbb, +zbs, +zcb, +zcmp, +zcmt

    .pushsection .bss.ext_area, "aw", @nobits
    .balign 4
ext_area:
    .space 48
    .popsection

    .pushsection .rodata.ext_lbu, "a", @progbits
    .balign 4
ext_lbu_word:
    .word {lbu_word}
    .popsection

    // CLIC: `mtvt` is aligned to the table's size in the facts.
    .pushsection .rodata.ext_vectors, "a", @progbits
    .balign {vector_bytes}
ext_vectors:
    .rept {vector_words}
    .word ext_trap
    .endr
    .popsection

    // Zc 1.0.4, Zcmt: `jvt.base` is 64-byte aligned; entries 0–31 serve
    // `cm.jt`, 32–255 `cm.jalt`.
    .pushsection .rodata.ext_jvt, "a", @progbits
    .balign 64
ext_jvt_table:
    .word ext_jt_target
    .rept 31
    .word 0
    .endr
    .word ext_jalt_target
    .popsection

    .section .text.ext_trap, "ax", @progbits
    .balign 64
ext_trap:
    csrrw t0, mscratch, t0
    sw t1, 20(t0)
    csrr t1, mepc
    sw t1, 28(t0)
    csrr t1, mtval
    sw t1, 32(t0)
    csrr t1, mcause
    sw t1, 24(t0)
    bgez t1, 1f
    // An interrupt: counted, and `MIE` stays clear past the `mret`.
    lw t1, 36(t0)
    addi t1, t1, 1
    sw t1, 36(t0)
    li t1, {mpie}
    csrc mstatus, t1
1:
    la t1, ext_recover
    csrw mepc, t1
    lw t1, 20(t0)
    csrrw t0, mscratch, t0
    mret

    .section .text.ext_enter, "ax", @progbits
    .balign 4
ext_enter:
    la t0, ext_area
    sw sp, 0(t0)
    csrr t1, mtvec
    sw t1, 8(t0)
    csrr t1, {mtvt}
    sw t1, 12(t0)
    csrr t1, mscratch
    sw t1, 16(t0)
    sw zero, 24(t0)
    sw zero, 28(t0)
    sw zero, 32(t0)
    sw zero, 36(t0)
    sw zero, 40(t0)
    csrw mscratch, t0
    la t1, ext_vectors
    csrw {mtvt}, t1
    la t1, ext_trap
    ori t1, t1, 3
    csrw mtvec, t1
    ret

    .section .text.ext_leave, "ax", @progbits
    .balign 4
ext_recover:
    la t0, ext_area
    lw sp, 0(t0)
    lw t1, 40(t0)
    beqz t1, 1f
    lw t1, 44(t0)
    csrw jvt, t1
1:
    li a0, 0
    li a1, 1
ext_leave:
    la t0, ext_area
    lw t1, 8(t0)
    csrw mtvec, t1
    lw t1, 12(t0)
    csrw {mtvt}, t1
    lw t1, 16(t0)
    csrw mscratch, t1
    lw ra, 60(sp)
    lw s0, 56(sp)
    lw s1, 52(sp)
    lw s2, 48(sp)
    lw s3, 44(sp)
    lw s4, 40(sp)
    lw s5, 36(sp)
    lw s6, 32(sp)
    lw s7, 28(sp)
    lw s8, 24(sp)
    lw s9, 20(sp)
    lw s10, 16(sp)
    lw s11, 12(sp)
    addi sp, sp, 64
    ret

    .macro CASE name
    .section .text.\name, "ax", @progbits
    .balign 4
    .global \name
    .type \name, @function
\name:
    addi sp, sp, -64
    sw ra, 60(sp)
    sw s0, 56(sp)
    sw s1, 52(sp)
    sw s2, 48(sp)
    sw s3, 44(sp)
    sw s4, 40(sp)
    sw s5, 36(sp)
    sw s6, 32(sp)
    sw s7, 28(sp)
    sw s8, 24(sp)
    sw s9, 20(sp)
    sw s10, 16(sp)
    sw s11, 12(sp)
    mv t6, a0
    call ext_enter
    li s0, {s0}
    li s1, {s1}
    li s2, {s2}
    .endm

    .macro END name
    li a1, 0
    j ext_leave
    .size \name, . - \name
    .endm

    CASE ext_case_misa
    csrr a0, misa
    END ext_case_misa

    CASE ext_case_zba
    li a1, 3
    li a2, 5
    sh1add a0, a1, a2
    END ext_case_zba

    CASE ext_case_zbb
    li a1, 0x10000
    clz a0, a1
    END ext_case_zbb

    CASE ext_case_zbs
    li a1, 0
    li a2, 31
    bset a0, a1, a2
    END ext_case_zbs

    CASE ext_case_zcb_mul
    li a0, 7
    li a1, 6
    c.mul a0, a1
    END ext_case_zcb_mul

    CASE ext_case_zcb_lbu
    la a1, ext_lbu_word
    c.lbu a0, 1(a1)
    END ext_case_zcb_lbu

    // The four words a push leaves, read at their addresses, then the pop:
    // the value is 1 when s0-s2 and sp are as before.
    CASE ext_case_push
    li ra, {ra}
    mv t5, sp
    cm.push {{ra, s0-s2}}, -16
    li s0, 0
    li s1, 0
    li s2, 0
    lw t0, 0(sp)
    sw t0, 0(t6)
    lw t0, 4(sp)
    sw t0, 4(t6)
    lw t0, 8(sp)
    sw t0, 8(t6)
    lw t0, 12(sp)
    sw t0, 12(t6)
    cm.pop {{ra, s0-s2}}, 16
    li a0, 0
    bne sp, t5, 1f
    li t0, {s0}
    bne s0, t0, 1f
    li t0, {s1}
    bne s1, t0, 1f
    li t0, {s2}
    bne s2, t0, 1f
    li a0, 1
1:
    END ext_case_push

    CASE ext_case_popret
    call ext_popret_callee
    sw s0, 0(t6)
    END ext_case_popret

    CASE ext_case_popretz
    call ext_popretz_callee
    sw s0, 0(t6)
    END ext_case_popretz

    CASE ext_case_mva01s
    cm.mva01s s0, s1
    sw a0, 0(t6)
    sw a1, 4(t6)
    END ext_case_mva01s

    CASE ext_case_mvsa01
    li s0, 0
    li s1, 0
    li a0, {s0}
    li a1, {s1}
    cm.mvsa01 s0, s1
    sw s0, 0(t6)
    sw s1, 4(t6)
    END ext_case_mvsa01

    // `jvt` is read first: without Zcmt that read is the illegal
    // instruction and nothing has changed.
    CASE ext_case_zcmt
    csrr t5, jvt
    sw t5, 12(t6)
    la t0, ext_area
    sw t5, 44(t0)
    li t1, 1
    sw t1, 40(t0)
    la t1, ext_jvt_table
    csrw jvt, t1
    li a0, 0
    li a1, 0
    cm.jt 0
ext_after_jt:
    cm.jalt 32
    csrw jvt, t5
    la t0, ext_area
    sw zero, 40(t0)
    csrr t1, jvt
    sw a0, 0(t6)
    sw a1, 4(t6)
    sw t1, 8(t6)
    END ext_case_zcmt

    CASE ext_case_fence_i
    fence.i
    li a0, 1
    END ext_case_fence_i

    // MIE is set for two instructions: a raised line is taken here and
    // ends the case.
    CASE ext_case_control
    csrsi mstatus, {mie}
    nop
    nop
    csrci mstatus, {mie}
    li a0, 0
    END ext_case_control

    CASE ext_case_push_masked
    cm.push {{ra, s0}}, -16
    csrr a0, mstatus
    cm.pop {{ra, s0}}, 16
    END ext_case_push_masked

    .section .text.ext_callees, "ax", @progbits
    .balign 4
ext_popret_callee:
    cm.push {{ra, s0}}, -16
    li s0, 0x77
    li a0, {callee_a0}
    cm.popret {{ra, s0}}, 16

ext_popretz_callee:
    cm.push {{ra, s0}}, -16
    li s0, 0x77
    li a0, {callee_a0}
    cm.popretz {{ra, s0}}, 16

ext_jt_target:
    li a0, {jt}
    j ext_after_jt

ext_jalt_target:
    li a1, {jalt}
    ret

    .section .text.ext_mask, "ax", @progbits
    .balign 4
    .global ext_mask
    .type ext_mask, @function
ext_mask:
    la t0, ext_area
    csrrci t1, mstatus, {mie}
    sw t1, 4(t0)
    ret
    .size ext_mask, . - ext_mask

    .global ext_unmask
    .type ext_unmask, @function
ext_unmask:
    la t0, ext_area
    lw t1, 4(t0)
    andi t1, t1, {mie}
    csrs mstatus, t1
    ret
    .size ext_unmask, . - ext_unmask

    .global ext_record
    .type ext_record, @function
ext_record:
    la t0, ext_area
    lw t1, 24(t0)
    sw t1, 0(a0)
    lw t1, 28(t0)
    sw t1, 4(a0)
    lw t1, 32(t0)
    sw t1, 8(a0)
    lw t1, 36(t0)
    sw t1, 12(a0)
    ret
    .size ext_record, . - ext_record

    .option pop
"#,
    s0 = const S0_MARK,
    s1 = const S1_MARK,
    s2 = const S2_MARK,
    ra = const RA_MARK,
    callee_a0 = const CALLEE_A0,
    lbu_word = const LBU_WORD,
    jt = const JT_MARK,
    jalt = const JALT_MARK,
    mie = const MIE,
    mpie = const MPIE,
    mtvt = const oer_portable_riscv::clic::MTVT,
    vector_words = const VECTOR_WORDS,
    vector_bytes = const VECTOR_WORDS * 4,
);

/// `mstatus.MIE` and `mstatus.MPIE` (privileged ISA, `mstatus`).
const MIE: u32 = MSTATUS_MIE;
const MPIE: u32 = 1 << 7;
/// One hart's vector table, its length and alignment in words.
const VECTOR_WORDS: usize = oer_chips_family_platform_runtime::stacks::VECTOR_TABLE_WORDS;

// Each is defined above with the C ABI; it saves and restores every
// callee-saved register, writes at most `out`'s four words, and requires
// `MIE` clear (`ext_mask` before it), which `run` gives it.
unsafe extern "C" {
    fn ext_case_misa(out: *mut [u32; 4]) -> u64;
    fn ext_case_zba(out: *mut [u32; 4]) -> u64;
    fn ext_case_zbb(out: *mut [u32; 4]) -> u64;
    fn ext_case_zbs(out: *mut [u32; 4]) -> u64;
    fn ext_case_zcb_mul(out: *mut [u32; 4]) -> u64;
    fn ext_case_zcb_lbu(out: *mut [u32; 4]) -> u64;
    fn ext_case_push(out: *mut [u32; 4]) -> u64;
    fn ext_case_popret(out: *mut [u32; 4]) -> u64;
    fn ext_case_popretz(out: *mut [u32; 4]) -> u64;
    fn ext_case_mva01s(out: *mut [u32; 4]) -> u64;
    fn ext_case_mvsa01(out: *mut [u32; 4]) -> u64;
    fn ext_case_zcmt(out: *mut [u32; 4]) -> u64;
    fn ext_case_fence_i(out: *mut [u32; 4]) -> u64;
    fn ext_case_control(out: *mut [u32; 4]) -> u64;
    fn ext_case_push_masked(out: *mut [u32; 4]) -> u64;
    fn ext_mask();
    fn ext_unmask();
    fn ext_record(out: *mut [u32; 4]);
}

/// Calls `case`'s entry, each by its name: the result is the value in its
/// low word and 1 in its high word when an exception ended it.
///
/// # Safety
///
/// `MIE` is clear.
unsafe fn call(case: Case, out: &mut [u32; 4]) -> u64 {
    let out: *mut [u32; 4] = out;
    match case {
        // SAFETY: `call`'s contract keeps `MIE` clear; `out` is four words
        // of its own.
        Case::Misa => unsafe { ext_case_misa(out) },
        // SAFETY: `call`'s contract keeps `MIE` clear; `out` is four words
        // of its own.
        Case::Zba => unsafe { ext_case_zba(out) },
        // SAFETY: `call`'s contract keeps `MIE` clear; `out` is four words
        // of its own.
        Case::Zbb => unsafe { ext_case_zbb(out) },
        // SAFETY: `call`'s contract keeps `MIE` clear; `out` is four words
        // of its own.
        Case::Zbs => unsafe { ext_case_zbs(out) },
        // SAFETY: `call`'s contract keeps `MIE` clear; `out` is four words
        // of its own.
        Case::ZcbMul => unsafe { ext_case_zcb_mul(out) },
        // SAFETY: `call`'s contract keeps `MIE` clear; `out` is four words
        // of its own.
        Case::ZcbLbu => unsafe { ext_case_zcb_lbu(out) },
        // SAFETY: `call`'s contract keeps `MIE` clear; `out` is four words
        // of its own.
        Case::Push => unsafe { ext_case_push(out) },
        // SAFETY: `call`'s contract keeps `MIE` clear; `out` is four words
        // of its own.
        Case::PopRet => unsafe { ext_case_popret(out) },
        // SAFETY: `call`'s contract keeps `MIE` clear; `out` is four words
        // of its own.
        Case::PopRetZ => unsafe { ext_case_popretz(out) },
        // SAFETY: `call`'s contract keeps `MIE` clear; `out` is four words
        // of its own.
        Case::MoveToArguments => unsafe { ext_case_mva01s(out) },
        // SAFETY: `call`'s contract keeps `MIE` clear; `out` is four words
        // of its own.
        Case::MoveToSaved => unsafe { ext_case_mvsa01(out) },
        // SAFETY: `call`'s contract keeps `MIE` clear; `out` is four words
        // of its own.
        Case::TableJump => unsafe { ext_case_zcmt(out) },
        // SAFETY: `call`'s contract keeps `MIE` clear; `out` is four words
        // of its own.
        Case::FenceI => unsafe { ext_case_fence_i(out) },
        // SAFETY: `call`'s contract keeps `MIE` clear; `out` is four words
        // of its own.
        Case::Control => unsafe { ext_case_control(out) },
        // SAFETY: `call`'s contract keeps `MIE` clear; `out` is four words
        // of its own.
        Case::PushMasked => unsafe { ext_case_push_masked(out) },
    }
}

/// What the line the masked cases raise offers them: raise it, read it,
/// lower it.
pub trait Line {
    fn raise(&self);
    fn raised(&self) -> bool;
    fn lower(&self);
}

/// Runs `case` with `MIE` clear; the two masked cases with `line` raised
/// for their length, lowered before `MIE` returns.
pub fn run(case: Case, line: &impl Line) -> Record {
    let raises = matches!(case, Case::Control | Case::PushMasked);
    let mut words = [0_u32; 4];
    let mut record = [0_u32; 4];
    // SAFETY: the masking pair is defined above; between them the code
    // touches no lock and makes no call that waits.
    unsafe { ext_mask() };
    if raises {
        line.raise();
    }
    // SAFETY: `MIE` is clear.
    let result = unsafe { call(case, &mut words) };
    let still_raised = line.raised();
    if raises {
        line.lower();
    }
    // SAFETY: `record` is this frame's own four words.
    unsafe { ext_record(&raw mut record) };
    // SAFETY: the line is lowered; `MIE` returns as `ext_mask` found it.
    unsafe { ext_unmask() };
    if case == Case::PushMasked {
        words[0] = u32::from(still_raised);
    }
    let [cause, pc, value, interrupts] = record;
    let [v0, v1, v2, v3, t0, t1, t2, t3] = result.to_le_bytes();
    let trapped = u32::from_le_bytes([t0, t1, t2, t3]) != 0;
    Record {
        value: u32::from_le_bytes([v0, v1, v2, v3]),
        words,
        end: if trapped {
            End::Trapped { cause, pc, value }
        } else {
            End::Returned
        },
        interrupts,
    }
}
