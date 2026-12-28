    // The runtime's traps: the exception entry `mtvec` names, one entry per
    // hart and CPU line in the hart's vector table (`mtvt`), and their one
    // checked exit. The runtime's build generates, from the chip facts' lines
    // and harts, the macros `RUNTIME_ISR_ENTRIES` (an `ISR_ENTRY hart, line`
    // for every line but 0 of every hart), plus the constructor of the typed Rust vector
    // tables. An image's table names the entries of its rows alone and the one entry
    // `_runtime_isr_unserved` for every other line; each entry has a section of its own, so
    // that the link leaves out those nobody names.
    // This text holds what every assembly entry shares and invokes the macro.
    // `stacks.rs` assembles, before the generated text and this one, the
    // macro `RECORD_RA hart`: in a trace build it stores the interrupted `ra`
    // into the hart's word of the SRAM static `INTERRUPTED_RA` through `t1`;
    // otherwise its body is empty and the entries are unchanged. It assembles
    // them with the operands:
    //   {frame_bytes}      size_of!(TrapFrame)
    //   frame_* operands   offset_of!(TrapFrame, field), named for its field
    //   {fs}               mstatus.FS
    //   {mie}              mstatus.MIE
    //   {mintthresh}       the CLIC threshold CSR
    //   {tcontrol}         the trigger control CSR
    //   {mte}              tcontrol.MTE
    //   {mpte_shift}       the bits from tcontrol.MPTE down to tcontrol.MTE
    //
    // Every entry swaps `sp` with `mscratch` before its first memory access
    // and saves the interrupted caller registers, `mstatus`, `mepc`,
    // `mcause`, `mtval`, the threshold and `tcontrol` in a TrapFrame on the hart's
    // SRAM interrupt stack before it admits a nested interrupt; it
    // turns the FPU off, since no trap saves the floating-point registers,
    // and calls its one handler directly. An interrupt's entry gives its
    // handler the triggers of the context it interrupted, which the trap
    // moved to `tcontrol.MPTE`, so the interrupt stack's guard fires in
    // handlers. The exit closes nesting first, restores `mcause` (its `mpil`
    // is the level `mret` returns to), `mepc`, `tcontrol` (its MPTE is the
    // MTE `mret` returns to), `mstatus` and the threshold from that frame,
    // then the registers and the stack, and returns. Nested traps thus keep
    // each level's trigger state: a trap overwrites MPTE, the frame does not.
    //
    // Frame size and every member offset come from TrapFrame through const
    // operands; the assembly has no independent copy of its Rust layout.
    .section .trap.runtime, "ax", @progbits
    .option push
    .option norelax
    .option norvc

    // Absolute stack-analysis metadata: no storage or hardware address.
    .global _runtime_exception_frames
    .set _runtime_exception_frames, {exception_frames}

    // Stage two's entry calls this first, before it copies the SRAM text:
    // it lies in ordinary text in PSRAM, not in the copied trap text.
    .pushsection .text._runtime_stack_bootstrap, "ax", @progbits
    .balign 4
    .global _runtime_stack_bootstrap
    .type _runtime_stack_bootstrap, @function
_runtime_stack_bootstrap:
    RUNTIME_STACKS_PAINT
    RUNTIME_BOOT_TASK_TOP sp
    RUNTIME_BOOT_IRQ_TOP t0
    csrw mscratch, t0
    ret
    .size _runtime_stack_bootstrap, . - _runtime_stack_bootstrap
    .popsection

    // Swap before the first memory access. The second CSR exchange keeps
    // the interrupted t0 in mscratch and gives t0 the other stack pointer:
    //
    // outer:  sp = IRQ top, t0 = task sp
    // nested: sp = task sp, t0 = interrupted IRQ sp
    //
    // The unsigned comparison tells internal SRAM from PSRAM. A nested entry
    // swaps sp and t0 back with register-only XORs; both paths then take an
    // aligned frame on the SRAM stack. While a handler runs, mscratch holds
    // the task sp, so deeper nesting goes the same way.
    .macro TRAP_ENTER
    csrrw sp, mscratch, sp
    csrrw t0, mscratch, t0
    bltu sp, t0, 90f

    xor sp, sp, t0
    xor t0, sp, t0
    xor sp, sp, t0
    addi sp, sp, -{frame_bytes}
    sw t1, {frame_t1}(sp)
    sw zero, {frame_outermost}(sp)
    // The interrupted handler's sp is just above this frame.
    addi t1, sp, {frame_bytes}
    sw t1, {frame_sp}(sp)
    j 91f

90:
    addi sp, sp, -{frame_bytes}
    sw t1, {frame_t1}(sp)
    li t1, 1
    sw t1, {frame_outermost}(sp)
    sw t0, {frame_sp}(sp)

91:
    // Capture the synchronous cause before any handler or platform operation.
    csrr t1, mcause
    sw t1, {frame_mcause}(sp)
    csrr t1, mepc
    sw t1, {frame_mepc}(sp)
    csrr t1, mtval
    sw t1, {frame_mtval}(sp)
    csrr t1, mstatus
    sw t1, {frame_mstatus}(sp)
    sw ra, {frame_ra}(sp)
    // Both paths saved t1 before using it to recover the interrupted t0.
    csrr t1, mscratch
    sw t1, {frame_t0}(sp)
    sw t2, {frame_t2}(sp)
    sw t3, {frame_t3}(sp)
    sw t4, {frame_t4}(sp)
    sw t5, {frame_t5}(sp)
    sw t6, {frame_t6}(sp)
    sw a0, {frame_a0}(sp)
    sw a1, {frame_a1}(sp)
    sw a2, {frame_a2}(sp)
    sw a3, {frame_a3}(sp)
    sw a4, {frame_a4}(sp)
    sw a5, {frame_a5}(sp)
    sw a6, {frame_a6}(sp)
    sw a7, {frame_a7}(sp)
    csrr t1, {mintthresh}
    sw t1, {frame_mintthresh}(sp)
    csrr t1, {tcontrol}
    sw t1, {frame_tcontrol}(sp)
    li t1, {fs}
    csrc mstatus, t1
    csrw mscratch, t0
    .endm

    // The trial: an interrupt's entry stays on the stack it finds.
    .macro INTERRUPT_ENTER
    addi sp, sp, -{frame_bytes}
    sw t1, {frame_t1}(sp)
    sw t0, {frame_t0}(sp)
    // Capture the synchronous cause before any handler or platform operation.
    csrr t1, mcause
    sw t1, {frame_mcause}(sp)
    csrr t1, mepc
    sw t1, {frame_mepc}(sp)
    csrr t1, mtval
    sw t1, {frame_mtval}(sp)
    csrr t1, mstatus
    sw t1, {frame_mstatus}(sp)
    sw ra, {frame_ra}(sp)
    sw t2, {frame_t2}(sp)
    sw t3, {frame_t3}(sp)
    sw t4, {frame_t4}(sp)
    sw t5, {frame_t5}(sp)
    sw t6, {frame_t6}(sp)
    sw a0, {frame_a0}(sp)
    sw a1, {frame_a1}(sp)
    sw a2, {frame_a2}(sp)
    sw a3, {frame_a3}(sp)
    sw a4, {frame_a4}(sp)
    sw a5, {frame_a5}(sp)
    sw a6, {frame_a6}(sp)
    sw a7, {frame_a7}(sp)
    csrr t1, {mintthresh}
    sw t1, {frame_mintthresh}(sp)
    csrr t1, {tcontrol}
    sw t1, {frame_tcontrol}(sp)
    li t1, {fs}
    csrc mstatus, t1
    .endm

    .macro TRAP_RESTORE_REGISTERS
    lw ra, {frame_ra}(sp)
    lw t0, {frame_t0}(sp)
    lw t1, {frame_t1}(sp)
    lw t2, {frame_t2}(sp)
    lw t3, {frame_t3}(sp)
    lw t4, {frame_t4}(sp)
    lw t5, {frame_t5}(sp)
    lw t6, {frame_t6}(sp)
    lw a0, {frame_a0}(sp)
    lw a1, {frame_a1}(sp)
    lw a2, {frame_a2}(sp)
    lw a3, {frame_a3}(sp)
    lw a4, {frame_a4}(sp)
    lw a5, {frame_a5}(sp)
    lw a6, {frame_a6}(sp)
    lw a7, {frame_a7}(sp)
    .endm

    // Exceptions enter at mtvec's base (CLIC mode: `[interrupts]
    // mtvec-alignment-bytes`), as does an interrupt of a non-vectored line:
    // the start leaves none. The handler records the fault and
    // never returns.
    .balign {mtvec_alignment}
    .global _start_trap
    .type _start_trap, @function
_start_trap:
    TRAP_ENTER
    mv a0, sp
    call oer_exception_handler
3:
    j 3b
    .size _start_trap, . - _start_trap

    // One hardware-vector entry: enter, record the interrupted `ra` (a
    // trace build only; `t1` is saved), turn the triggers on when they were
    // on in what the trap interrupted (MTE = MPTE), admit nesting (the CLIC
    // lets only a higher level in), call the line's handler, exit. The
    // exception entry leaves them off: a store into the interrupt stack's
    // guard trapped to it, and its own frame lies below that guard.
    .macro ISR_ENTRY hart, line
    .pushsection .trap.runtime.isr_h\hart\()_l\line, "ax", @progbits
    .balign 4
    .global _runtime_isr_h\hart\()_l\line
    .type _runtime_isr_h\hart\()_l\line, @function
_runtime_isr_h\hart\()_l\line:
    INTERRUPT_ENTER
    RECORD_RA \hart
    csrr t1, {tcontrol}
    srli t1, t1, {mpte_shift}
    andi t1, t1, {mte}
    csrs {tcontrol}, t1
    csrsi mstatus, {mie}
    call __oer_interrupt_h\hart\()_l\line
    j _runtime_isr_exit
    .size _runtime_isr_h\hart\()_l\line, . - _runtime_isr_h\hart\()_l\line
    .popsection
    .endm

    RUNTIME_ISR_ENTRIES

    // The one entry of every line the image's table has no row for, on every hart. No code
    // has a right to such a line, so it is closed: an interrupt of it is what no hardware
    // of ours must do. Its handler closes the line and marks it, and the interrupted code
    // goes on. It runs with interrupts masked from the trap to its `mret`, some 105
    // instructions, which hold off every line of the hart: too few to be worth admitting
    // nesting. Its handler takes the line from the frame, which holds the trap's cause. It
    // records no `ra`: the
    // record's reader runs in an entry of its own.
    .balign 4
    .global _runtime_isr_unserved
    .type _runtime_isr_unserved, @function
_runtime_isr_unserved:
    INTERRUPT_ENTER
    csrr t1, {tcontrol}
    srli t1, t1, {mpte_shift}
    andi t1, t1, {mte}
    csrs {tcontrol}, t1
    mv a0, sp
    call oer_unserved_interrupt
    j _runtime_isr_exit
    .size _runtime_isr_unserved, . - _runtime_isr_unserved

    .balign 4
    .global _runtime_isr_exit
    .type _runtime_isr_exit, @function
_runtime_isr_exit:
    csrci mstatus, {mie}
    lw t0, {frame_mcause}(sp)
    csrw mcause, t0
    lw t0, {frame_mepc}(sp)
    csrw mepc, t0
    lw t0, {frame_tcontrol}(sp)
    csrw {tcontrol}, t0
    lw t0, {frame_mstatus}(sp)
    csrw mstatus, t0
    lw t0, {frame_mintthresh}(sp)
    csrw {mintthresh}, t0
    TRAP_RESTORE_REGISTERS
    addi sp, sp, {frame_bytes}
    mret
    .size _runtime_isr_exit, . - _runtime_isr_exit

    .option pop
