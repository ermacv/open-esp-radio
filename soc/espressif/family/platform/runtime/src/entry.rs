// Stage two does not return through the bootloader reset entry. It owns data,
// BSS, the SRAM interrupt closure and vector registers, and initializes each
// one before entering Rust or enabling interrupts. It runs on the facts-defined
// boot hart only; a secondary hart enters only through its generated entry.
core::arch::global_asm!(
    r#"
    .section .text._start, "ax", @progbits
    .balign 4
    .global _runtime_start
    .type _runtime_start, @function
_runtime_start:
    .option push
    .option norelax
    csrr t0, mhartid
    li t1, {boot_hart}
    bne t0, t1, 99f
    // The flash's window was the bootstrap's: this program has nothing there, and is closed to
    // it by one write of the hart's memory attributes, unless its image asks for the window.
"#,
    include_str!(concat!(env!("OUT_DIR"), "/flash-window.s")),
    r#"
    la gp, __global_pointer$
    // Leave the bootstrap's SRAM stack first: the copies and clears below
    // own the whole internal SRAM, the bootstrap's stack included.
    call _runtime_stack_bootstrap
"#,
    include_str!(concat!(env!("OUT_DIR"), "/entry-sections.s")),
    r#"
    fence.i
    la t0, _start_trap
    ori t0, t0, {clic_mode}
    csrw mtvec, t0
    la t0, _runtime_mtvt
    csrw {mtvt}, t0
    .option pop
    call _runtime_enable_fpu
    tail runtime_main
    // Only the facts-defined boot hart runs the runtime from here: a
    // secondary hart's boot word names only its own generated entry
    // (`_runtime_start_h<N>`, below) or zero, so a stale address that ROM
    // hands to another hart stops here, before the hart touches data, the
    // stacks or any peripheral. It spins: the handoff scan decodes no `wfi`.
99:
    j 99b
    .size _runtime_start, . - _runtime_start

"#,
    boot_hart = const crate::BOOT_HART,
    mtvt = const oer_portable_machine_riscv::clic::MTVT,
    clic_mode = const oer_portable_machine_riscv::machine::MTVEC_CLIC_MODE,
);

// A core with the F extension (`riscv32imafc`) starts its task code with the
// FPU on and a clear rounding/exception state; the trap entries turn it off
// for handlers. A core without it (`riscv32imac`) has no FPU state, and
// `fscsr` would be an illegal instruction.
#[cfg(target_feature = "f")]
core::arch::global_asm!(
    r#"
    .section .text.runtime_fpu, "ax", @progbits
    .balign 4
    .global _runtime_enable_fpu
    .type _runtime_enable_fpu, @function
_runtime_enable_fpu:
    li t0, {fs}
    csrrs zero, mstatus, t0
    .option push
    .option arch, +f
    fscsr zero
    .option pop
    ret
    .size _runtime_enable_fpu, . - _runtime_enable_fpu
"#,
    fs = const oer_portable_machine_riscv::machine::status::FS_MASK,
);

#[cfg(not(target_feature = "f"))]
core::arch::global_asm!(
    r#"
    .section .text.runtime_fpu, "ax", @progbits
    .balign 4
    .global _runtime_enable_fpu
    .type _runtime_enable_fpu, @function
_runtime_enable_fpu:
    ret
    .size _runtime_enable_fpu, . - _runtime_enable_fpu
"#
);

// A secondary hart's entry, instantiated once per secondary hart from the chip
// facts (`secondary.s`, after the PMA program it expands), with the entry's and
// its fault stub's symbols as the generator names them. The ROM's `main`
// path jumps here with interrupts enabled, its own trap vector and stack. The
// entry touches no stack and no data but the SRAM handshake until it installs
// its own: it masks interrupts with its first instruction, installs its
// fault stub, aligned as `mtvec` in CLIC mode needs (keeping the inherited vector mode), reports
// ENTERED and waits for the boot hart's ACK, which follows the boot word's
// retirement. It then refuses any PMP entry, disables every PMA entry and
// programs the chip's chain, synchronizes its
// instruction fetch, installs `gp`, its PSRAM task stack and the FPU, and
// tail-calls its Rust root. It never initializes data or BSS: the boot hart
// did. Any fault stores its kind and observations, then FAULT, and waits.
// The section is not kept: an image that never launches the hart links none
// of it.
#[cfg(chip_vectors)]
core::arch::global_asm!(
    r#"
    .macro SECONDARY_ENTRY hart, entry, fault
    .pushsection .rwtext.secondary_h\hart, "ax", @progbits
    .balign {mtvec_alignment}
    .global \fault
    .type \fault, @function
\fault:
    li a0, {kind_exception}
    csrr a1, mcause
    csrr t0, mepc
    csrr t1, mtval
    .size \fault, . - \fault
    .global _runtime_secondary_report_h\hart
    .type _runtime_secondary_report_h\hart, @function
_runtime_secondary_report_h\hart:
    la t2, {handshake}
    sw a0, {kind}(t2)
    sw a1, {cause}(t2)
    sw t0, {pc}(t2)
    sw t1, {value}(t2)
    fence w, w
    li t3, {fault}
    sw t3, {ready}(t2)
1:
    wfi
    j 1b
    .size _runtime_secondary_report_h\hart, . - _runtime_secondary_report_h\hart

    .balign 4
    .global \entry
    .type \entry, @function
\entry:
    csrrci zero, mstatus, {mie}
    csrr t0, mtvec
    andi t0, t0, {mtvec_mode}
    la t1, \fault
    or t1, t1, t0
    csrw mtvec, t1
    la t2, {handshake}
    li t3, {entered_value}
    sw t3, {entered}(t2)
    li t4, {ack_value}
2:
    lw t3, {ack}(t2)
    bne t3, t4, 2b
    fence r, iorw
    li a0, {kind_pmp}
    li t0, 0
    li a1, 0
    csrr t1, pmpcfg0
    bne t1, t0, _runtime_secondary_report_h\hart
    li a1, 1
    csrr t1, pmpcfg1
    bne t1, t0, _runtime_secondary_report_h\hart
    li a1, 2
    csrr t1, pmpcfg2
    bne t1, t0, _runtime_secondary_report_h\hart
    li a1, 3
    csrr t1, pmpcfg3
    bne t1, t0, _runtime_secondary_report_h\hart
    // Measured: each entry that no ROM code writes, before this start writes any.
    li a0, 3
    li t0, 0x08000000
    li a1, 0
    csrr t1, 0xbc0
    bne t1, t0, _runtime_secondary_report_h\hart
    li a1, 1
    csrr t1, 0xbc1
    bne t1, t0, _runtime_secondary_report_h\hart
    li a1, 2
    csrr t1, 0xbc2
    bne t1, t0, _runtime_secondary_report_h\hart
    li a1, 3
    csrr t1, 0xbc3
    bne t1, t0, _runtime_secondary_report_h\hart
    li a1, 4
    csrr t1, 0xbc4
    bne t1, t0, _runtime_secondary_report_h\hart
    li a1, 5
    csrr t1, 0xbc5
    bne t1, t0, _runtime_secondary_report_h\hart
    li a1, 6
    csrr t1, 0xbc6
    bne t1, t0, _runtime_secondary_report_h\hart
    li a1, 7
    csrr t1, 0xbc7
    bne t1, t0, _runtime_secondary_report_h\hart
    li a1, 8
    csrr t1, 0xbc8
    bne t1, t0, _runtime_secondary_report_h\hart
    li a1, 9
    csrr t1, 0xbc9
    bne t1, t0, _runtime_secondary_report_h\hart
    li a1, 10
    csrr t1, 0xbca
    bne t1, t0, _runtime_secondary_report_h\hart
    li a1, 11
    csrr t1, 0xbcb
    bne t1, t0, _runtime_secondary_report_h\hart
    li a1, 12
    csrr t1, 0xbcc
    bne t1, t0, _runtime_secondary_report_h\hart
    PMA_PROGRAM
    fence.i
    .option push
    .option norelax
    la gp, __global_pointer$
    .option pop
    RUNTIME_STACK_TOP sp, \hart
    call _runtime_enable_fpu
    tail runtime_secondary_main_h\hart
    .size \entry, . - \entry
    .popsection
    .endm
"#,
    include_str!(concat!(env!("OUT_DIR"), "/secondary.s")),
    handshake = sym crate::secondary::HANDSHAKE,
    mtvec_alignment = const crate::vectors::MTVEC_ALIGNMENT_BYTES,
    mie = const oer_portable_machine_riscv::machine::status::MIE,
    mtvec_mode = const oer_portable_machine_riscv::machine::MTVEC_MODE,
    entered = const core::mem::offset_of!(crate::secondary::Handshake, entered),
    ack = const core::mem::offset_of!(crate::secondary::Handshake, ack),
    ready = const core::mem::offset_of!(crate::secondary::Handshake, ready),
    kind = const core::mem::offset_of!(crate::secondary::Handshake, kind),
    cause = const core::mem::offset_of!(crate::secondary::Handshake, cause),
    pc = const core::mem::offset_of!(crate::secondary::Handshake, pc),
    value = const core::mem::offset_of!(crate::secondary::Handshake, value),
    entered_value = const crate::secondary::ENTERED,
    ack_value = const crate::secondary::ACK,
    fault = const crate::secondary::FAULT,
    kind_exception = const crate::secondary::EarlyKind::Exception as u32,
    kind_pmp = const crate::secondary::EarlyKind::Pmp as u32,
);

// Each secondary hart's entry marker, its one `SecondaryEntry` mint and its
// Rust root, generated from the chip's hart geometry.
#[cfg(chip_vectors)]
include!(concat!(env!("OUT_DIR"), "/secondary.rs"));
