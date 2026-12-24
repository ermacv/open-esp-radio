//! Reset runs on the boot hart only, with interrupts masked. The ESP image
//! loader places initialized SRAM segments at their linked addresses; reset
//! clears only BSS, preserving noinit and retained memory. All bounds and
//! the stack placement are supplied by the bootstrap linker script.
core::arch::global_asm!(
    include_str!(concat!(env!("OUT_DIR"), "/entry.s")),
    include_str!(concat!(env!("OUT_DIR"), "/pma.s")),
    include_str!(concat!(env!("OUT_DIR"), "/trap.s")),
    r#"
    .section .init, "ax", @progbits
    .balign 4
    .global _start
    .type _start, @function
_start:
    csrci mstatus, {mie}
    csrr t0, mhartid
    li t1, {boot_hart}
    bne t0, t1, 9f
    .option push
    .option norelax
    la gp, __global_pointer$
    BOOTSTRAP_STACK_TOP sp
    .option pop
    la t0, _bootstrap_trap
    csrw mtvec, t0
    BOOTSTRAP_CLEAR
    call _bootstrap_enable_fpu
    // The chip's PMA chain, each write read back, before the first PSRAM
    // access: the ROM's entries leave PSRAM unwritable. Its outcome goes to
    // `bootstrap_main` (`a0` zero, or the failed kind with `a1` the write's
    // index, `a2` the value written, `a3` the value read), which reports it
    // once the console is up.
    PMA_PROGRAM 8f, {pma_failed}
    li a0, 0
8:
    mv a2, t0
    mv a3, t1
    fence.i
    tail bootstrap_main
9:
    wfi
    j 9b
    .size _start, . - _start

    // The hart keeps no lower bits of `mtvec`: off its boundary the entry would be whatever
    // lies below it, and a fault of the bring-up would run the start's code again.
    .section .trap, "ax", @progbits
    EXCEPTION_ENTRY_ALIGN
    .global _bootstrap_trap
    .type _bootstrap_trap, @function
_bootstrap_trap:
    csrci mstatus, {mie}
3:
    wfi
    j 3b
    .size _bootstrap_trap, . - _bootstrap_trap
"#,
    mie = const oer_portable_machine_riscv::machine::status::MIE,
    boot_hart = const oer_soc_espressif_family_contracts_layout::boot::BOOT_HART,
    pma_failed = const crate::startup::PMA_FAILED,
);

#[cfg(target_feature = "f")]
core::arch::global_asm!(
    r#"
    .section .init.fpu, "ax", @progbits
    .global _bootstrap_enable_fpu
    .type _bootstrap_enable_fpu, @function
_bootstrap_enable_fpu:
    li t0, {fs}
    csrrs zero, mstatus, t0
    .option push
    .option arch, +f
    fscsr zero
    .option pop
    ret
    .size _bootstrap_enable_fpu, . - _bootstrap_enable_fpu
"#,
    fs = const oer_portable_machine_riscv::machine::status::FS_MASK,
);
#[cfg(not(target_feature = "f"))]
core::arch::global_asm!(
    r#"
    .section .init.fpu, "ax", @progbits
    .global _bootstrap_enable_fpu
    .type _bootstrap_enable_fpu, @function
_bootstrap_enable_fpu:
    ret
    .size _bootstrap_enable_fpu, . - _bootstrap_enable_fpu
"#
);
