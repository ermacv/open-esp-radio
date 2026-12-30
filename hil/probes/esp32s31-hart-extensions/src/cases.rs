//! The cases' machine code and the probe's own trap handler.
//!
//! Every case is an assembly function of the C ABI, and so is every
//! helper: each is entered at its start and has its type and size. A case
//! saves `ra` and `s0`–`s11` in its own frame, then calls `ext_enter` with
//! the address of its own recovery point: `ext_enter` keeps it and installs
//! the probe's trap handler (`mscratch` points at `EXT_AREA`, `mtvec` at
//! `ext_trap`, CLIC mode kept, and `mtvt` at `ext_vectors`, every entry of
//! which is `ext_trap`, so that an exception and any interrupt, vectored
//! or not, end there). The case runs its instruction, sets 0 in `a1`,
//! calls `ext_restore` to put the three CSRs back, restores its registers
//! and returns. A trap records `mcause`, `mepc` and `mtval`, takes the
//! case's `sp` back from `EXT_AREA` and returns (`mret`) to the case's
//! recovery point, which sets the value 0 and 1 in `a1` and ends the case
//! the same way: the case's own code never loads `sp`. An interrupt is also counted, and `mstatus.MPIE` is cleared so
//! that the recovery runs with `MIE` clear and the line does not enter
//! again.
//!
//! A case runs between `ext_mask` (clears `MIE`, keeps the old `mstatus`)
//! and `ext_unmask` (sets `MIE` again when it was set): the runtime's
//! handlers never see the probe's vectors, and a line the probe raises is
//! lowered before `MIE` returns. The image is compiled with the facts'
//! extensions; the cases write each instruction themselves (`.option
//! arch`), so that each is checked whatever the compiler chooses to emit.
//!
//! `EXT_AREA` words: 0 the case's `sp`, 4 `mstatus` at `ext_mask`, 8
//! `mtvec`, 12 `mtvt`, 16 `mscratch`, 20 the handler's `t1`, 24 `mcause`,
//! 28 `mepc`, 32 `mtval`, 36 interrupts taken, 40 the case's recovery
//! point.
//!
//! Hart 1 runs the cases, and either hart reads a register ([`read`]), one at a time:
//! `EXT_AREA` is one, and hart 0 reads only while hart 1 has nothing to do.

use core::sync::atomic::AtomicU32;

use oer_hil_services_hart_extensions::{
    Access, Buffers, CALLEE_A0, Case, End, LBU_WORD, LINE, Look, MSTATUS_MIE, PAGE, RA_MARK,
    REGISTERS, Record, S0_MARK, S1_MARK, S2_MARK, SIDE, STORED, TIMED, is_around, middle, pattern,
};
use oer_portable_values_bounded::Index;

core::arch::global_asm!(
    r#"
    .option push
    .option arch, +zba, +zbb, +zbs, +zcb, +zcmp

    .pushsection .bss.ext_area, "aw", @nobits
    .balign 4
ext_area:
    .space 44
    .popsection

    .pushsection .rodata.ext_lbu, "a", @progbits
    .balign 4
ext_lbu_word:
    .word {lbu_word}
    .popsection

    // CLIC: a table `mtvt` names lies on the facts'
    // `vector-table-alignment-bytes` (64 on the S31), as the runtime's
    // does. A trap vector table lies where the runtime's (`.trap.mtvt`)
    // does, in the executable `.isr.text`.
    .pushsection .trap.ext_vectors, "a", @progbits
    .balign {vector_alignment}
    .type ext_vectors, @object
ext_vectors:
    .rept {vector_words}
    .word ext_trap
    .endr
    .size ext_vectors, . - ext_vectors
    .popsection

    .section .text.ext_trap, "ax", @progbits
    .balign 64
    .type ext_trap, @function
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
    // The case's recovery point, entered with the case's own `sp`.
    lw t1, 40(t0)
    csrw mepc, t1
    lw sp, 0(t0)
    lw t1, 20(t0)
    csrrw t0, mscratch, t0
    mret
    .size ext_trap, . - ext_trap

    .section .text.ext_enter, "ax", @progbits
    .balign 4
    .type ext_enter, @function
ext_enter:
    la t0, ext_area
    sw sp, 0(t0)
    sw a0, 40(t0)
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
    csrw mscratch, t0
    la t1, ext_vectors
    csrw {mtvt}, t1
    la t1, ext_trap
    ori t1, t1, {clic_mode}
    csrw mtvec, t1
    ret
    .size ext_enter, . - ext_enter

    .section .text.ext_restore, "ax", @progbits
    .balign 4
    .type ext_restore, @function
ext_restore:
    la t0, ext_area
    lw t1, 8(t0)
    csrw mtvec, t1
    lw t1, 12(t0)
    csrw {mtvt}, t1
    lw t1, 16(t0)
    csrw mscratch, t1
    ret
    .size ext_restore, . - ext_restore

    // The end of every case: the CSRs back, then the case's registers.
    // `a0` and `a1` are kept in `s0` and `s1`, which the epilogue restores.
    .macro LEAVE
    mv s0, a0
    mv s1, a1
    call ext_restore
    mv a0, s0
    mv a1, s1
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
    .endm

    // Each case's `.global` stands before its `CASE`, outside the macro,
    // so that a reader of the source sees every symbol this assembly
    // defines (the ROM facts' check of foreign declarations).
    .macro CASE name
    .section .text.\name, "ax", @progbits
    .balign 4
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
    la a0, \name\()_recover
    call ext_enter
    li s0, {s0}
    li s1, {s1}
    li s2, {s2}
    .endm

    // A trap resumes here (`mret`); `ext_trap` gave `sp` back.
    .macro END name
    li a1, 0
    LEAVE
\name\()_recover:
    li a0, 0
    li a1, 1
    LEAVE
    .size \name, . - \name
    .endm

    .global ext_case_misa
    CASE ext_case_misa
    csrr a0, misa
    END ext_case_misa

    // `mtvt`'s low bits, at `MIE` = 0: no interrupt is vectored while
    // the ones stand, and an exception enters through `mtvec`.
    .global ext_case_mtvt_low
    CASE ext_case_mtvt_low
    csrr t0, {mtvt}
    li t2, 0xfff
    or t1, t0, t2
    csrw {mtvt}, t1
    csrr a0, {mtvt}
    csrw {mtvt}, t0
    csrr t2, {mtvt}
    sw t0, 0(t6)
    sw t1, 4(t6)
    sw t2, 8(t6)
    END ext_case_mtvt_low

    // One of the registers' reads: the one that `ext_registers` finds at `a1`.
    .global ext_case_register
    CASE ext_case_register
    call ext_registers
    END ext_case_register

    // One access at `a1`, of the value `a2` for a store, then, unless `a3` is zero, as many
    // as are timed in a row. A refused access is told some instructions late: they pass before
    // the case ends.
    .macro TOLD
    fence
    .rept 32
    nop
    .endr
    .endm
    // The cycles of what `\access` does, each waiting for the one before it by `t1`, if it
    // loads there.
    .macro TIMED access:vararg
    beqz a3, 3f
    csrr t3, mcycle
    .rept {timed}
    \access
    .endr
    csrr t4, mcycle
    sub t4, t4, t3
    sw t4, 12(t6)
3:
    .endm
    .macro WAITED
    and t1, t1, zero
    add a1, a1, t1
    .endm
    .macro LOAD_HALF
    lhu t1, 0(a1)
    WAITED
    .endm
    .macro LOAD_WORD
    lw t1, 0(a1)
    WAITED
    .endm
    .macro LOAD_FLOAT
    flw fa0, 0(a1)
    fmv.x.w t1, fa0
    WAITED
    .endm

    // What our compiler makes of a half and of a word where it holds a misaligned access for
    // none (rustc 1.101.0, `opt-level=s`).
    .macro OCTETS_LOAD_HALF
    lbu t2, 1(a1)
    lbu t1, 0(a1)
    slli t2, t2, 8
    or t1, t1, t2
    .endm
    .macro OCTETS_LOAD_WORD
    lbu t2, 1(a1)
    lbu t4, 2(a1)
    lbu t5, 3(a1)
    lbu t1, 0(a1)
    slli t2, t2, 8
    slli t4, t4, 16
    slli t5, t5, 24
    or t1, t1, t2
    or t4, t4, t5
    or t1, t1, t4
    .endm
    .macro OCTETS_STORE_HALF
    srli t1, a2, 8
    sb a2, 0(a1)
    sb t1, 1(a1)
    .endm
    .macro OCTETS_STORE_WORD
    srli t1, a2, 24
    srli t2, a2, 16
    srli t4, a2, 8
    sb a2, 0(a1)
    sb t4, 1(a1)
    sb t2, 2(a1)
    sb t1, 3(a1)
    .endm
    .macro WAITED_OCTETS_LOAD_HALF
    OCTETS_LOAD_HALF
    WAITED
    .endm
    .macro WAITED_OCTETS_LOAD_WORD
    OCTETS_LOAD_WORD
    WAITED
    .endm

    .global ext_case_load_half_by_octets
    CASE ext_case_load_half_by_octets
    OCTETS_LOAD_HALF
    mv a0, t1
    TOLD
    TIMED WAITED_OCTETS_LOAD_HALF
    END ext_case_load_half_by_octets

    .global ext_case_load_word_by_octets
    CASE ext_case_load_word_by_octets
    OCTETS_LOAD_WORD
    mv a0, t1
    TOLD
    TIMED WAITED_OCTETS_LOAD_WORD
    END ext_case_load_word_by_octets

    .global ext_case_store_half_by_octets
    CASE ext_case_store_half_by_octets
    OCTETS_STORE_HALF
    TOLD
    TIMED OCTETS_STORE_HALF
    END ext_case_store_half_by_octets

    .global ext_case_store_word_by_octets
    CASE ext_case_store_word_by_octets
    OCTETS_STORE_WORD
    TOLD
    TIMED OCTETS_STORE_WORD
    END ext_case_store_word_by_octets

    .global ext_case_load_half
    CASE ext_case_load_half
    lhu a0, 0(a1)
    TOLD
    TIMED LOAD_HALF
    END ext_case_load_half

    .global ext_case_load_word
    CASE ext_case_load_word
    lw a0, 0(a1)
    TOLD
    TIMED LOAD_WORD
    END ext_case_load_word

    .global ext_case_load_float
    CASE ext_case_load_float
    li t0, {fs}
    csrs mstatus, t0
    flw fa0, 0(a1)
    fmv.x.w a0, fa0
    TOLD
    TIMED LOAD_FLOAT
    END ext_case_load_float

    .global ext_case_store_half
    CASE ext_case_store_half
    sh a2, 0(a1)
    TOLD
    TIMED sh a2, 0(a1)
    END ext_case_store_half

    .global ext_case_store_word
    CASE ext_case_store_word
    sw a2, 0(a1)
    TOLD
    TIMED sw a2, 0(a1)
    END ext_case_store_word

    .global ext_case_store_float
    CASE ext_case_store_float
    li t0, {fs}
    csrs mstatus, t0
    fmv.w.x fa0, a2
    fsw fa0, 0(a1)
    TOLD
    TIMED fsw fa0, 0(a1)
    END ext_case_store_float

    .global ext_case_zba
    CASE ext_case_zba
    li a1, 3
    li a2, 5
    sh1add a0, a1, a2
    END ext_case_zba

    .global ext_case_zbb
    CASE ext_case_zbb
    li a1, 0x10000
    clz a0, a1
    END ext_case_zbb

    .global ext_case_zbs
    CASE ext_case_zbs
    li a1, 0
    li a2, 31
    bset a0, a1, a2
    END ext_case_zbs

    .global ext_case_zcb_mul
    CASE ext_case_zcb_mul
    li a0, 7
    li a1, 6
    c.mul a0, a1
    END ext_case_zcb_mul

    .global ext_case_zcb_lbu
    CASE ext_case_zcb_lbu
    la a1, ext_lbu_word
    c.lbu a0, 1(a1)
    END ext_case_zcb_lbu

    // The four words a push leaves, read at their addresses, then the pop:
    // the value is 1 when s0-s2 and sp are as before.
    .global ext_case_push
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

    .global ext_case_popret
    CASE ext_case_popret
    call ext_popret_callee
    sw s0, 0(t6)
    END ext_case_popret

    .global ext_case_popretz
    CASE ext_case_popretz
    call ext_popretz_callee
    sw s0, 0(t6)
    END ext_case_popretz

    .global ext_case_mva01s
    CASE ext_case_mva01s
    cm.mva01s s0, s1
    sw a0, 0(t6)
    sw a1, 4(t6)
    END ext_case_mva01s

    .global ext_case_mvsa01
    CASE ext_case_mvsa01
    li s0, 0
    li s1, 0
    li a0, {s0}
    li a1, {s1}
    cm.mvsa01 s0, s1
    sw s0, 0(t6)
    sw s1, 4(t6)
    END ext_case_mvsa01

    .global ext_case_fence_i
    CASE ext_case_fence_i
    fence.i
    li a0, 1
    END ext_case_fence_i

    // MIE is set for two instructions: a raised line is taken here and
    // ends the case.
    .global ext_case_control
    CASE ext_case_control
    csrsi mstatus, {mie}
    nop
    nop
    csrci mstatus, {mie}
    li a0, 0
    END ext_case_control

    .global ext_case_push_masked
    CASE ext_case_push_masked
    cm.push {{ra, s0}}, -16
    csrr a0, mstatus
    cm.pop {{ra, s0}}, 16
    END ext_case_push_masked

    .section .text.ext_popret_callee, "ax", @progbits
    .balign 4
    .type ext_popret_callee, @function
ext_popret_callee:
    cm.push {{ra, s0}}, -16
    li s0, 0x77
    li a0, {callee_a0}
    cm.popret {{ra, s0}}, 16
    .size ext_popret_callee, . - ext_popret_callee

    .section .text.ext_popretz_callee, "ax", @progbits
    .balign 4
    .type ext_popretz_callee, @function
ext_popretz_callee:
    cm.push {{ra, s0}}, -16
    li s0, 0x77
    li a0, {callee_a0}
    cm.popretz {{ra, s0}}, 16
    .size ext_popretz_callee, . - ext_popretz_callee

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
    mie = const MIE,
    mpie = const MPIE,
    fs = const FS,
    timed = const TIMED,
    mtvt = const oer_portable_machine_riscv::clic::MTVT,
    clic_mode = const oer_portable_machine_riscv::machine::MTVEC_CLIC_MODE,
    vector_words = const VECTOR_WORDS,
    vector_alignment = const oer_soc_espressif_family_platform_runtime::stacks::VECTOR_TABLE_ALIGNMENT_BYTES,
);

/// The reads of the registers, one instruction and its return each, found by counting `a1`
/// down: an address computed to jump by is one that the image's stack analysis cannot place.
macro_rules! reads {
    ($($name:literal $csr:literal;)*) => {
        core::arch::global_asm!(
            ".pushsection .text.ext_registers, \"ax\", @progbits",
            ".balign 4",
            ".global ext_registers",
            ".type ext_registers, @function",
            "ext_registers:",
            $(
                "bnez a1, 1f",
                concat!("csrr a0, ", stringify!($csr)),
                "ret",
                "1: addi a1, a1, -1",
            )*
            // Past the table: its index has no such value.
            "ret",
            ".size ext_registers, . - ext_registers",
            ".popsection",
        );
    };
}
oer_hil_services_hart_extensions::registers!(reads);

/// `mstatus.MIE` and `mstatus.MPIE` (privileged ISA, `mstatus`).
const MIE: u32 = MSTATUS_MIE;
const MPIE: u32 = 1 << 7;
/// The lower bit of `mstatus.FS` (privileged ISA, `mstatus`): with it the hart has its
/// floating-point registers.
const FS: u32 = 1 << 13;
/// One hart's vector table, its length and alignment in words.
const VECTOR_WORDS: usize = oer_soc_espressif_family_platform_runtime::stacks::VECTOR_TABLE_WORDS;

// Each is defined above with the C ABI; it saves and restores every
// callee-saved register, writes at most `out`'s four words, and requires
// `MIE` clear (`ext_mask` before it), which `run` gives it.
unsafe extern "C" {
    fn ext_case_misa(out: *mut [u32; 4]) -> u64;
    fn ext_case_mtvt_low(out: *mut [u32; 4]) -> u64;
    fn ext_case_register(out: *mut [u32; 4], at: usize) -> u64;
    fn ext_case_load_half(out: *mut [u32; 4], at: usize, value: u32, timed: u32) -> u64;
    fn ext_case_load_word(out: *mut [u32; 4], at: usize, value: u32, timed: u32) -> u64;
    fn ext_case_load_float(out: *mut [u32; 4], at: usize, value: u32, timed: u32) -> u64;
    fn ext_case_store_half(out: *mut [u32; 4], at: usize, value: u32, timed: u32) -> u64;
    fn ext_case_store_word(out: *mut [u32; 4], at: usize, value: u32, timed: u32) -> u64;
    fn ext_case_store_float(out: *mut [u32; 4], at: usize, value: u32, timed: u32) -> u64;
    fn ext_case_load_half_by_octets(out: *mut [u32; 4], at: usize, value: u32, timed: u32) -> u64;
    fn ext_case_load_word_by_octets(out: *mut [u32; 4], at: usize, value: u32, timed: u32) -> u64;
    fn ext_case_store_half_by_octets(out: *mut [u32; 4], at: usize, value: u32, timed: u32) -> u64;
    fn ext_case_store_word_by_octets(out: *mut [u32; 4], at: usize, value: u32, timed: u32) -> u64;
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
        // SAFETY: `call`'s contract keeps `MIE` clear, so no interrupt is
        // vectored through `mtvt` while its low bits are ones; the case
        // writes the address back before it ends; `out` is four words of
        // its own.
        Case::MtvtLowBits => unsafe { ext_case_mtvt_low(out) },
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

/// Read register `at` of the service's table on the running hart, with `MIE` clear. The area
/// that the cases keep is one for both harts, so the other runs none meanwhile.
pub fn read(at: Index<{ REGISTERS.len() }>) -> Record {
    let mut words = [0_u32; 4];
    let mut record = [0_u32; 4];
    // SAFETY: the masking pair is defined above; between them the code touches no lock and
    // makes no call that waits.
    unsafe { ext_mask() };
    // SAFETY: `MIE` is clear, `words` is four words of this frame's, and the index lies in the
    // table that made the reads.
    let result = unsafe { ext_case_register(&raw mut words, at.get()) };
    // SAFETY: `record` is this frame's own four words.
    unsafe { ext_record(&raw mut record) };
    // SAFETY: nothing was raised; `MIE` returns as `ext_mask` found it.
    unsafe { ext_unmask() };
    recorded(result, words, record)
}

const _: () = if LINE != oer_soc_espressif_esp32s31_ip_cache_block::LINE_BYTES {
    panic!("the service's line is the caches'");
};
const SRAM_WORDS: usize = ((LINE + 2 * SIDE) / 4) as usize;
const PSRAM_WORDS: usize = ((PAGE + 2 * SIDE) / 4) as usize;

oer_soc_espressif_family_contracts_layout::zeroed_static! {
    static SRAM: [AtomicU32; SRAM_WORDS] = zeroed in critical_bss "misaligned";
}
static PSRAM: [AtomicU32; PSRAM_WORDS] = [const { AtomicU32::new(0) }; PSRAM_WORDS];

/// The address of `buffer`, whose octets the cases reach by their numbers.
fn start(buffer: &'static [AtomicU32]) -> u32 {
    u32::from_le_bytes(buffer.as_ptr().expose_provenance().to_le_bytes())
}

pub fn buffers() -> Buffers {
    Buffers {
        sram: middle(start(&SRAM), LINE),
        psram: middle(start(&PSRAM), PAGE),
    }
}

/// Whether the twelve octets around `at` lie in one of the buffers.
pub fn is_ours(at: u32) -> bool {
    let Buffers { sram, psram } = buffers();
    is_around(sram, at) || is_around(psram, at)
}

/// The case of `access`, called.
///
/// # Safety
///
/// `MIE` is clear, `out` is four words of the caller's, and a store's place at `at` is nobody
/// else's.
unsafe fn made(access: Access, out: *mut [u32; 4], at: usize, timed: u32) -> u64 {
    match access {
        // SAFETY: the caller's.
        Access::LoadHalf => unsafe { ext_case_load_half(out, at, STORED, timed) },
        // SAFETY: the caller's.
        Access::LoadWord => unsafe { ext_case_load_word(out, at, STORED, timed) },
        // SAFETY: the caller's.
        Access::LoadFloat => unsafe { ext_case_load_float(out, at, STORED, timed) },
        // SAFETY: the caller's.
        Access::StoreHalf => unsafe { ext_case_store_half(out, at, STORED, timed) },
        // SAFETY: the caller's.
        Access::StoreWord => unsafe { ext_case_store_word(out, at, STORED, timed) },
        // SAFETY: the caller's.
        Access::StoreFloat => unsafe { ext_case_store_float(out, at, STORED, timed) },
        // SAFETY: the caller's.
        Access::LoadHalfByOctets => unsafe { ext_case_load_half_by_octets(out, at, STORED, timed) },
        // SAFETY: the caller's.
        Access::LoadWordByOctets => unsafe { ext_case_load_word_by_octets(out, at, STORED, timed) },
        // SAFETY: the caller's.
        Access::StoreHalfByOctets => unsafe {
            ext_case_store_half_by_octets(out, at, STORED, timed)
        },
        // SAFETY: the caller's.
        Access::StoreWordByOctets => unsafe {
            ext_case_store_word_by_octets(out, at, STORED, timed)
        },
    }
}

/// Make `access` at `at` on the running hart, with `MIE` clear, as [`read`] reads a register. The
/// caller has a store go to the buffers alone.
pub fn reach(access: Access, at: u32, look: Look) -> Record {
    let first = at.wrapping_sub(4);
    if is_ours(at) {
        for address in first..at.wrapping_add(8) {
            // SAFETY: an octet of the probe's own buffer, whose statics lend it for writing by
            // their atomics, and which nobody else reads or writes while this case runs.
            unsafe {
                core::ptr::with_exposed_provenance_mut::<u8>(address as usize)
                    .write_volatile(pattern(address));
            }
        }
    }
    let mut words = [0_u32; 4];
    let mut record = [0_u32; 4];
    let out = &raw mut words;
    let place = at as usize;
    let timed = u32::from(look == Look::Around);
    // SAFETY: the masking pair is defined above; between them the code touches no lock and
    // makes no call that waits.
    unsafe { ext_mask() };
    // SAFETY: `MIE` is clear and `out` is four words of this frame's. A load changes no memory:
    // it gives a word or faults, which the probe's handler takes. A store goes to the
    // probe's own buffers.
    let result = unsafe { made(access, out, place, timed) };
    // SAFETY: `record` is this frame's own four words.
    unsafe { ext_record(&raw mut record) };
    // SAFETY: nothing was raised; `MIE` returns as `ext_mask` found it.
    unsafe { ext_unmask() };
    if look == Look::Around {
        for (word, from) in words.iter_mut().zip([0, 4, 8]) {
            let octets = [0, 1, 2, 3].map(|octet: u32| {
                let address = first.wrapping_add(from).wrapping_add(octet) as usize;
                // SAFETY: an octet in a memory that is mapped, as who asked to look around says;
                // the load changes nothing.
                unsafe { core::ptr::with_exposed_provenance::<u8>(address).read_volatile() }
            });
            *word = u32::from_le_bytes(octets);
        }
    }
    recorded(result, words, record)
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
    recorded(result, words, record)
}

/// The record of a call's `result`, its `words` and what the handler kept.
fn recorded(result: u64, words: [u32; 4], record: [u32; 4]) -> Record {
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
