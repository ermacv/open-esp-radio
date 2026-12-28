//! SOURCE: RISC-V Privileged Architecture, machine CSRs (`mhartid`,
//! `mstatus`, trap CSRs, `mcycle`, `mcycleh`, `minstret`, `minstreth`) and
//! Wait for Interrupt; RISC-V
//! Unprivileged ISA, Zicntr (stable RV32 high/low/high counter read), FENCE and
//! Zifencei; RISC-V CLIC specification (threshold and status); RISC-V Debug
//! Specification, Sdtrig (trigger selection, control and NAPOT store matching).
use crate::clic::HartLevel;
use core::arch::asm;

use oer_portable_values_counter::Reading;

use crate::HartCycles;

/// The machine registers read here by their numbers.
///
/// SOURCE: RISC-V Privileged Architecture, "CSR Listing" (the
/// machine-level registers).
mod number {
    pub(super) const MHARTID: u16 = 0xf14;
    pub(super) const MCYCLE: u16 = 0xb00;
    pub(super) const MCYCLEH: u16 = 0xb80;
    pub(super) const MINSTRET: u16 = 0xb02;
    pub(super) const MINSTRETH: u16 = 0xb82;
    pub(super) const MTVEC: u16 = 0x305;
    pub(super) const MSCRATCH: u16 = 0x340;
    pub(super) const MEPC: u16 = 0x341;
    pub(super) const MCAUSE: u16 = 0x342;
    pub(super) const MTVAL: u16 = 0x343;
}

/// This hart's machine register `CSR`, one whose read changes nothing of the
/// machine's that a program relies on: the ones named here and an implementer's own,
/// checked at build.
#[inline(always)]
fn read<const CSR: u16>() -> usize {
    const {
        match CSR {
            number::MHARTID
            | number::MCYCLE
            | number::MCYCLEH
            | number::MINSTRET
            | number::MINSTRETH
            | number::MTVEC
            | number::MSCRATCH
            | number::MEPC
            | number::MCAUSE
            | number::MTVAL
            | crate::clic::MTVT
            | crate::clic::MINTSTATUS
            // An implementer's: `read_custom`.
            | 0x7c0..=0x7ff
            | 0xbc0..=0xbff
            | 0xfc0..=0xfff => {}
            _ => panic!("a register read here is one of the named or an implementer's own"),
        }
    }
    let value;
    // SAFETY: the read of a register named above changes no state of the
    // hart, and that of an implementer's own may change that register alone; neither
    // accesses memory, and the output carries no authority. A register that the hart
    // has not is an illegal instruction, which traps.
    unsafe {
        asm!("csrr {value}, {csr}", value = out(reg) value, csr = const CSR,
            options(nomem, nostack, preserves_flags))
    };
    value
}

/// This hart's register `CSR` of those that its implementer defines, from the machine-level
/// ranges that the specification leaves to them; another number does not compile. What it says,
/// and what a read of it does, is for the caller to know of its core.
///
/// ```compile_fail,E0080
/// // `mepc`.
/// let _ = oer_portable_machine_riscv::read_custom::<0x341>();
/// ```
///
/// SOURCE: RISC-V Privileged Architecture, "CSR Listing": the machine-level ranges 0x7C0 to
/// 0x7FF, 0xBC0 to 0xBFF and 0xFC0 to 0xFFF are of custom use.
#[inline(always)]
pub fn read_custom<const CSR: u16>() -> usize {
    const {
        match CSR {
            0x7c0..=0x7ff | 0xbc0..=0xbff | 0xfc0..=0xfff => {}
            _ => panic!("a register of an implementer's own lies in the ranges left to them"),
        }
    }
    read::<CSR>()
}

#[inline(always)]
pub fn hart_id() -> usize {
    read::<{ number::MHARTID }>()
}

/// This hart's cycle counter, its low 32 bits: they wrap in seconds, so a span
/// that can be longer is read by [`cycle64`].
#[inline(always)]
pub fn cycle32() -> Reading<HartCycles> {
    Reading::new(read::<{ number::MCYCLE }>() as u32)
}

/// This hart's cycle counter whole, read high, low, high.
pub fn cycle64() -> Reading<HartCycles, u64> {
    loop {
        let before = read::<{ number::MCYCLEH }>() as u32;
        let low = cycle32().count();
        // The second high read detects rollover during the low read.
        let after = read::<{ number::MCYCLEH }>() as u32;
        if before == after {
            return Reading::new((u64::from(before) << 32) | u64::from(low));
        }
    }
}

/// A measure: the low word of the retired-instruction counter.
#[inline(always)]
pub fn instret32() -> u32 {
    read::<{ number::MINSTRET }>() as u32
}

/// The machine retired-instruction counter, read high/low/high like
/// [`cycle64`].
pub fn instret64() -> u64 {
    loop {
        let before = read::<{ number::MINSTRETH }>() as u32;
        let low = read::<{ number::MINSTRET }>() as u32;
        // The second high read detects rollover during the low read.
        let after = read::<{ number::MINSTRETH }>() as u32;
        if before == after {
            return (u64::from(before) << 32) | u64::from(low);
        }
    }
}

#[inline(always)]
pub fn wait_for_interrupt() {
    // SAFETY: wfi waits on this hart and does not access memory. It is legal
    // with MIE clear; a locally enabled pending interrupt resumes the hart.
    unsafe { asm!("wfi", options(nomem, nostack)) };
}

/// Mask this hart's machine interrupts for `body`, restoring only MIE.
/// Nested calls preserve the outer mask. No cross-hart exclusion is implied.
#[inline(always)]
pub fn interrupt_free<R>(body: impl FnOnce() -> R) -> R {
    struct Restore(usize);
    impl Drop for Restore {
        fn drop(&mut self) {
            if self.0 & crate::machine::status::MIE != 0 {
                // SAFETY: restore the caller's MIE bit; the memory clobber
                // keeps the body inside the masked interval.
                unsafe {
                    asm!("csrsi mstatus, {mie}", mie = const crate::machine::status::MIE, options(nostack))
                };
            }
        }
    }
    let previous;
    // SAFETY: change only this hart's MIE; the memory clobber prevents
    // compiler reordering across the masked interval.
    unsafe {
        asm!("csrrci {previous}, mstatus, {mie}", previous = out(reg) previous,
        mie = const crate::machine::status::MIE, options(nostack))
    };
    let _restore = Restore(previous);
    body()
}

/// Set only this hart's `mstatus.MIE`. This provides no cross-hart exclusion.
///
/// # Safety
///
/// Nothing on this hart relies on the mask any more: memory that it alone kept
/// from the interrupts is not in use.
#[inline(always)]
pub unsafe fn enable_interrupts() {
    // SAFETY: changing this hart's interrupt admission accesses no memory.
    unsafe {
        asm!("csrsi mstatus, {mie}", mie = const crate::machine::status::MIE, options(nomem, nostack))
    };
}

/// Clear only this hart's `mstatus.MIE`.
#[inline(always)]
pub fn disable_interrupts() {
    // SAFETY: masking this hart's interrupts accesses no memory.
    unsafe {
        asm!("csrci mstatus, {mie}", mie = const crate::machine::status::MIE, options(nomem, nostack))
    };
}

/// Raise the current hart's CLIC threshold to its maximum, which admits no
/// level, returning the one before.
#[inline(always)]
pub fn mask_interrupt_threshold() -> HartLevel {
    let previous: usize;
    // SAFETY: the threshold changes only local interrupt admission, not memory.
    unsafe {
        asm!("csrrw {previous}, {csr}, {threshold}", previous = out(reg) previous,
            threshold = in(reg) usize::from(HartLevel::HIGHEST.byte()), csr = const crate::clic::MINTTHRESH,
            options(nomem, nostack))
    };
    HartLevel::of_byte(oer_portable_values_bounded::bits::U8::<8>::field_usize::<0>(previous).get())
}

/// Restore a CLIC threshold and give pending interrupts three instructions
/// to enter before the caller continues. Compiler barriers remain the caller's.
/// SOURCE: esp-hal 1f646c5 `esp-sync/src/raw.rs` (`SingleCoreInterruptLock`).
///
/// # Safety
///
/// As for [`enable_interrupts`]: nothing on this hart relies on the mask any
/// more.
#[inline(always)]
pub unsafe fn restore_interrupt_threshold(threshold: HartLevel) {
    // SAFETY: writing the local threshold and three nops access no memory.
    unsafe {
        asm!("csrw {csr}, {threshold}", "nop", "nop", "nop",
            threshold = in(reg) usize::from(threshold.byte()), csr = const crate::clic::MINTTHRESH,
            options(nomem, nostack))
    };
}

/// Disable this hart's interrupts, synchronize instruction fetch and enter stage two.
///
/// # Safety
/// `ENTRY` must be the checked entry of a published stage-two image whose
/// entry installs its own stack. Interrupts are disabled inside this operation.
#[inline(always)]
pub unsafe fn jump_to_entry<const ENTRY: usize>() -> ! {
    // SAFETY: the caller supplies the checked entry of a published image;
    // interrupts stay disabled across the barriers and the jump.
    unsafe {
        asm!(
            "csrci mstatus, {mie}",
            "fence rw, rw",
            "fence.i",
            // t1, not t0: `jr t0` is a return to the analysis (the alternate link register).
            "li t1, {entry}",
            "jr t1",
            entry = const ENTRY,
            mie = const crate::machine::status::MIE,
            options(noreturn),
        )
    }
}

/// Install the current hart's CLIC trap entry, vector table and interrupt stack,
/// then synchronize instruction fetch.
///
/// # Safety
/// `mtvec` must name a live, aligned trap entry (including its mode bits), and
/// `mtvt` a live, aligned vector table. Every entry must implement the trap ABI
/// that uses `mscratch = stack_top` and must retain all memory it can reach.
/// `stack_top` must bound the hart's exclusive, writable interrupt stack.
/// Call in thread mode with interrupts disabled and keep them disabled until
/// all three registers are installed. No intervening exception may use a
/// partially installed configuration.
#[inline(always)]
pub unsafe fn install_trap_stack(mtvec: usize, mtvt: usize, stack_top: usize) {
    // SAFETY: the caller supplies the live trap ABI, vector memory and exclusive
    // stack, and excludes dispatch through a partially installed configuration.
    unsafe {
        asm!("csrw mtvec, {mtvec}", "csrw {mtvt_csr}, {mtvt}",
            "csrw mscratch, {top}", "fence.i", mtvec = in(reg) mtvec,
            mtvt = in(reg) mtvt, top = in(reg) stack_top,
            mtvt_csr = const crate::clic::MTVT, options(nostack))
    };
}

/// Program a machine-mode store watchpoint for the NAPOT encoding `data2`.
/// A debugger-owned trigger (`dmode`) stays unchanged. The caller coordinates
/// trigger selection with other local contexts; this grants no memory access.
#[inline(always)]
pub fn arm_store_trigger(select: usize, data2: usize) {
    use crate::trigger::{self, mcontrol};
    let current: usize;
    // SAFETY: selecting a trigger and reading its control access no memory.
    unsafe {
        asm!("csrw {tselect}, {select}", "csrr {current}, {tdata1}",
            tselect = const trigger::TSELECT, tdata1 = const trigger::TDATA1,
            select = in(reg) select, current = out(reg) current, options(nomem, nostack))
    };
    if current & mcontrol::DMODE != 0 {
        return;
    }
    // SAFETY: the trigger can raise a breakpoint but grants no memory access.
    // The memory clobber keeps guard programming ordered with surrounding accesses.
    unsafe {
        asm!("csrw {tcontrol}, {control}", "csrw {tdata1}, {data1}", "csrw {tdata2}, {data2}",
            tcontrol = const trigger::TCONTROL, tdata1 = const trigger::TDATA1,
            tdata2 = const trigger::TDATA2, control = in(reg) trigger::TCONTROL_MTE,
            data1 = in(reg) mcontrol::M | mcontrol::STORE | mcontrol::MATCH_NAPOT,
            data2 = in(reg) data2, options(nostack))
    };
}

/// Trap on this hart with an illegal-instruction exception: the fault a test
/// image raises on request to check its exception path end to end. The
/// trap entry records and resets; control never returns here.
///
/// SOURCE: RISC-V Unprivileged ISA, "C" Standard Extension: the 16-bit
/// all-zero encoding (`unimp`, `c.unimp` under C) is permanently illegal.
#[inline(never)]
pub fn illegal_instruction() -> ! {
    // SAFETY: the reserved encoding traps before it executes anything; the
    // trap entry saves this hart's registers as they are and never returns
    // here, so no memory or register Rust relies on changes.
    unsafe { asm!("unimp", options(noreturn, nomem, nostack)) }
}

/// Read the selected trigger's control and address without changing selection.
#[inline(always)]
pub fn selected_trigger_data() -> (usize, usize) {
    let (control, address);
    // SAFETY: CSR reads only; the output registers carry no memory authority.
    unsafe {
        asm!("csrr {control}, {tdata1}", "csrr {address}, {tdata2}",
            tdata1 = const crate::trigger::TDATA1, tdata2 = const crate::trigger::TDATA2,
            control = out(reg) control, address = out(reg) address, options(nomem, nostack))
    };
    (control, address)
}

/// Read the calling context's stack pointer; inlined so no call frame intervenes.
#[inline(always)]
pub fn stack_pointer() -> usize {
    let value;
    // SAFETY: reading sp changes no state and accesses no memory.
    unsafe { asm!("mv {value}, sp", value = out(reg) value, options(nomem, nostack)) };
    value
}

/// Read this hart's `mcause` without accessing memory.
#[inline(always)]
pub fn read_mcause() -> usize {
    read::<{ number::MCAUSE }>()
}

/// Read this hart's `mepc` without accessing memory.
#[inline(always)]
pub fn read_mepc() -> usize {
    read::<{ number::MEPC }>()
}

/// Read this hart's `mtval` without accessing memory.
#[inline(always)]
pub fn read_mtval() -> usize {
    read::<{ number::MTVAL }>()
}

/// Read this hart's `mscratch` without accessing memory.
#[inline(always)]
pub fn read_mscratch() -> usize {
    read::<{ number::MSCRATCH }>()
}

/// Read this hart's `mtvec` without accessing memory.
#[inline(always)]
pub fn read_mtvec() -> usize {
    read::<{ number::MTVEC }>()
}

/// Read this hart's `mtvt` without accessing memory.
#[inline(always)]
pub fn read_mtvt() -> usize {
    read::<{ crate::clic::MTVT }>()
}

/// Read this hart's `mintstatus` without accessing memory.
#[inline(always)]
pub fn read_mintstatus() -> usize {
    read::<{ crate::clic::MINTSTATUS }>()
}
