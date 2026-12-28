//! PSRAM thread stacks with per-hart SRAM interrupt stacks, and the
//! runtime's trap entries.
//!
//! The staged chips take interrupts through a CLIC with hardware vectoring.
//! The runtime owns both vector registers: `mtvec` names the exception entry
//! `_start_trap` (CLIC mode) and `mtvt` the hart's table in
//! `_runtime_mtvt`, `VECTOR_TABLE_WORDS` per hart, in SRAM; the build
//! generates every hart's line entries and the tables' constructor from the chip facts,
//! the image makes its tables of them by its rows ([`interrupt_table!`](crate::interrupt_table)),
//! and `vectors.s` holds the entries' common entry and exit. The word of line `n` of a row
//! holds `_runtime_isr_h<hart>_l<n>`, which swaps `sp` with `mscratch` before its
//! first memory access, saves the interrupted caller registers and
//! `mstatus`, `mepc`, `mcause` and the CLIC threshold on the hart-local SRAM
//! stack, admits nesting, calls the line's handler `__oer_interrupt_h<hart>_l<n>`
//! directly and leaves through `_runtime_isr_exit`, which
//! closes nesting, restores those CSRs from its frame and the original stack
//! immediately before `mret` (`vectors.s`). Nested traps stay on the
//! same SRAM stack; only the outermost trap swaps back to PSRAM. The word of every other
//! line holds `_runtime_isr_unserved`, one for all: it closes the line, marks it in the
//! platform's record and returns.
//!
//! No trap saves the floating-point registers, so every entry turns the FPU
//! off (`mstatus.FS`) until its `mret`: a floating-point instruction in
//! interrupt or exception code raises an illegal-instruction exception instead
//! of silently corrupting the interrupted task's registers (on a core without
//! the F extension the field reads zero and the writes do nothing). A debug
//! trigger watches each linked IRQ guard, unless the image declines the
//! guards (`isr_stack_guard` unset: no guard bytes and no arming code). Guard
//! coverage is reported and does not guarantee overflow capture.
//!
//! The runtime linker script reserves every hart's task stack and sizes each
//! interrupt stack from its bound or its image's declared size; this module finds them by
//! their bounding symbols.

#[cfg(target_arch = "riscv32")]
use core::ptr;
#[cfg(all(target_arch = "riscv32", oer_profile))]
use core::sync::atomic::{AtomicU32, Ordering};

#[cfg_attr(
    all(not(all(target_arch = "riscv32", stack_paint)), not(test)),
    expect(dead_code, reason = "an image that paints its stacks alone asks")
)]
mod depth;
#[cfg_attr(
    all(not(target_arch = "riscv32"), not(test)),
    expect(dead_code, reason = "the hart's code alone guards")
)]
mod guard;
#[cfg_attr(
    all(not(target_arch = "riscv32"), not(test)),
    expect(dead_code, reason = "the hart's vectors alone take the shift")
)]
mod tcontrol;
#[cfg(all(target_arch = "riscv32", stack_paint))]
pub use depth::{Depth, HartDepths};
mod stretch;
pub use stretch::Stretch;

#[cfg(target_arch = "riscv32")]
use oer_portable_machine_riscv::{
    clic,
    machine::{self, status},
    trigger,
};

/// The harts with an interrupt stack: the chip facts' harts.
#[cfg(all(target_arch = "riscv32", any(stack_paint, oer_profile)))]
use oer_soc_espressif_family_contracts_platform::HARTS;

/// The words of one hart's vector table in `_runtime_mtvt`, the table's
/// alignment in words, generated from the chip facts
/// (`vector-table-hart-slots`).
#[cfg(chip_vectors)]
pub use crate::vectors::VECTOR_TABLE_WORDS;

/// The alignment of a table `mtvt` names, generated from the chip facts
/// (`vector-table-alignment-bytes`): a table of a probe's own lies on it as
/// the runtime's does.
#[cfg(chip_vectors)]
pub use crate::vectors::VECTOR_TABLE_ALIGNMENT_BYTES;

#[cfg(all(chip_vectors, target_arch = "riscv32"))]
include!(concat!(env!("OUT_DIR"), "/guards.rs"));

/// Debug trigger of the interrupt-stack guard. Trigger 0 is the task stack
/// guard ([`guard_stack`]); trigger 1 stays free.
#[cfg(target_arch = "riscv32")]
const ISR_STACK_GUARD_TRIGGER: usize = 2;

/// Debug trigger of the task stack guard.
#[cfg(target_arch = "riscv32")]
const STACK_GUARD_TRIGGER: usize = 0;

/// Both triggers the runtime arms lie among the hart's debug triggers (the
/// chip facts' `debug-triggers`).
#[cfg(target_arch = "riscv32")]
const _: () = {
    let mut triggers: &[usize] = &[STACK_GUARD_TRIGGER, ISR_STACK_GUARD_TRIGGER];
    while let [trigger, rest @ ..] = triggers {
        if *trigger >= oer_soc_espressif_family_contracts_platform::DEBUG_TRIGGERS {
            panic!("the stack guards' triggers lie among the hart's debug triggers");
        }
        triggers = rest;
    }
};

#[cfg(target_arch = "riscv32")]
use crate::layout::{_runtime_mtvt, _start_trap};

#[cfg(target_arch = "riscv32")]
use oer_portable_values_address_space::{Address, Image, Offset};
#[cfg(target_arch = "riscv32")]
use oer_soc_espressif_family_contracts_platform::Hart;

/// `hart`'s interrupt stack; none where the image gives it none.
#[cfg(target_arch = "riscv32")]
#[inline(always)]
fn interrupt_stack(hart: Hart) -> Option<Stretch> {
    Stretch::linked(hart.at(&crate::layout::isr_stacks()))
}

/// The octets of `hart`'s interrupt stack; zero where the image gives it none.
#[cfg(target_arch = "riscv32")]
pub fn isr_stack_bytes(hart: Hart) -> Offset {
    interrupt_stack(hart).map_or(Offset::new(0), Stretch::length)
}

/// The two registers that a hart dispatches its traps through, as they are written.
#[cfg(target_arch = "riscv32")]
struct Vectors {
    /// The exception entry, in CLIC mode.
    mtvec: usize,
    /// The hart's table.
    mtvt: usize,
}

#[cfg(target_arch = "riscv32")]
fn vectors_of(hart: Hart) -> Vectors {
    const TABLE: usize = VECTOR_TABLE_WORDS * crate::vectors::VECTOR_TABLE_WORD_BYTES;
    // The harts' tables lie behind each other in the one static.
    let tables = ptr::addr_of!(_runtime_mtvt) as usize;
    Vectors {
        mtvec: ptr::addr_of!(_start_trap) as usize | machine::MTVEC_CLIC_MODE,
        mtvt: tables.wrapping_add(hart.get().wrapping_mul(TABLE)),
    }
}

/// Install this pre-admission hart's interrupt stack and vectors. The token is
/// the proof of the hart: it is made on it, cannot leave it and does not survive
/// interrupt admission. Interrupts remain disabled.
///
/// # Errors
/// A missing allocation or an invalid guard is a boot error.
#[cfg(target_arch = "riscv32")]
pub fn install_interrupt_stack<const H: u8>(
    admission: &mut crate::PreAdmission<H>,
) -> Result<(), crate::BootError> {
    // Safe architectural APIs can change MIE even while a token is held.
    // Mask here as well; the local token excludes an interrupt-context caller.
    oer_portable_machine_riscv::disable_interrupts();
    let hart = Hart::new(u32::from(admission.hart().id()))
        .map_err(|_| crate::BootError::NoInterruptStack)?;
    let stack = interrupt_stack(hart).ok_or(crate::BootError::NoInterruptStack)?;
    // A hart whose guard the image declines has no arming code: its stack has
    // no guard bytes and no trigger watches it.
    #[cfg(isr_stack_guard)]
    if const { ISR_STACK_GUARDS >> H & 1 == 1 } {
        guard_interrupt_stack(hart, stack)?;
    }
    let Vectors { mtvec, mtvt } = vectors_of(hart);
    // SAFETY: `mtvec` names `_start_trap`, which the assembly aligns to
    // `MTVEC_ALIGNMENT_BYTES`, and `mtvt` this hart's table in SRAM, aligned
    // to `[interrupts] vector-table-alignment-bytes`; the stack's end is
    // this hart's interrupt stack top, which every entry expects in
    // `mscratch`. Interrupts stay disabled, so no trap sees the registers
    // change.
    unsafe {
        oer_portable_machine_riscv::install_trap_stack(mtvec, mtvt, stack.end().get() as usize)
    };
    Ok(())
}

/// Arm trigger 0 as a store watchpoint on the guard below hart `H`'s
/// task stack, where the image places it: a hart whose guard it declines has
/// no arming code. A trigger a connected debugger owns stays its own. The
/// linked guard is the stack policy's.
///
/// Call with local interrupts disabled; the runtime reserves trigger 0 for
/// this guard.
#[cfg(all(target_arch = "riscv32", stack_guard))]
pub(crate) fn guard_stack<const H: u8>() -> Result<(), crate::BootError> {
    if const { STACK_GUARDS >> H & 1 == 0 } {
        return Ok(());
    }
    let hart = Hart::new(u32::from(H)).map_err(|_| crate::BootError::NoInterruptStack)?;
    let guard = Stretch::linked(&hart.at(&crate::layout::stack_symbols()).task_guard);
    let data2 = guard::napot_guard(guard)?;
    oer_portable_machine_riscv::arm_store_trigger(STACK_GUARD_TRIGGER, data2 as usize);
    Ok(())
}

/// Make every store into the aligned guard of this hart's interrupt
/// stack raise a breakpoint exception. Interrupt handlers run with the
/// triggers of the context they interrupted (`vectors.s`); the trap into
/// the exception entry clears `tcontrol.mte` and the entry leaves it clear,
/// so its own frame below the guard does not retrigger.
///
/// Called with local interrupts disabled; the runtime reserves trigger 2
/// for this hart's interrupt-stack guard.
#[cfg(all(target_arch = "riscv32", isr_stack_guard))]
fn guard_interrupt_stack(hart: Hart, stack: Stretch) -> Result<(), crate::BootError> {
    // The guard is the stack's lowest octets.
    let end = Offset::of_usize(hart.at(&crate::layout::stack_symbols()).guard)
        .and_then(|octets| stack.start().checked_add(octets));
    let guard = end.and_then(|end| Stretch::new(stack.start(), end));
    let data2 = guard::napot_guard(guard)?;
    oer_portable_machine_riscv::arm_store_trigger(ISR_STACK_GUARD_TRIGGER, data2 as usize);
    Ok(())
}

/// Whether `sp` lies in `hart`'s dedicated interrupt stack. Reads no memory,
/// so a panic in any context can ask.
#[cfg(target_arch = "riscv32")]
#[inline(always)]
pub(crate) fn on_interrupt_stack(hart: Hart, sp: Address<Image>) -> bool {
    interrupt_stack(hart).is_some_and(|stack| stack.holds_sp(sp))
}

/// How deep each hart's two stacks were written since the start, which painted every word of them.
///
/// It is the least that they were used: a function may leave the deepest words of its frame
/// unwritten. An entry that goes deeper meanwhile is seen by the next call.
#[cfg(all(target_arch = "riscv32", stack_paint))]
pub fn depths() -> [HartDepths; HARTS] {
    let interrupt = crate::layout::isr_stacks();
    let task = crate::layout::stack_symbols();
    Hart::ALL.map(|hart| HartDepths {
        task: written(hart.at(&task).task.clone()),
        interrupt: written(hart.at(&interrupt).clone()),
    })
}

/// How deep the stack between `bounds` was written; one that the image does not have was not.
#[cfg(all(target_arch = "riscv32", stack_paint))]
fn written(bounds: core::ops::Range<usize>) -> Depth {
    Stretch::linked(&bounds).map_or(Depth::of(Offset::new(0), core::iter::empty()), |stack| {
        Depth::of(stack.length(), words(stack))
    })
}

#[cfg(all(target_arch = "riscv32", chip_vectors))]
crate::placed_static! {
    /// The ends of each span of the image's code. They lie in SRAM for the fatal path, whose own
    /// words would else name memory that it may not touch.
    static CODE: [[&[u8; 0]; 2]; 3] = crate::layout::CODE, in critical_data "code_bounds";
}

/// Each span of the image's code.
#[cfg(all(target_arch = "riscv32", chip_vectors))]
pub(crate) fn code() -> [Option<Stretch>; 3] {
    CODE.each_ref()
        .map(|[start, end]| Stretch::linked(&(start.as_ptr().addr()..end.as_ptr().addr())))
}

/// The words of `hart`'s interrupt stack from `sp` up to its top; none where `sp` is not the
/// address of one of them.
#[cfg(all(target_arch = "riscv32", chip_vectors))]
pub(crate) fn above(hart: Hart, sp: Address<Image>) -> Option<impl Iterator<Item = u32>> {
    interrupt_stack(hart)?.part_above(sp).map(words)
}

/// The words of `part`, from its start up: of a stack that the linker's symbols bound, or of its
/// upper end from a word's address on.
#[cfg(all(target_arch = "riscv32", any(stack_paint, chip_vectors)))]
fn words(part: Stretch) -> impl Iterator<Item = u32> {
    (0..part.length().get() / 4).map(move |index| {
        let at = part.start().get().wrapping_add(index.wrapping_mul(4));
        let word: *const u32 = ptr::with_exposed_provenance(at as usize);
        #[expect(unsafe_code, reason = "a word of a stack, by the linker's bounds")]
        // SAFETY: `at` is the address of one of the whole words of a range that the linker script
        // reserved for one stack of this image, aligned to sixteen octets at both ends: mapped
        // memory, where any octets are a word. No reference to it is made. Its owner, this hart
        // or the other, may write the word meanwhile: the read is one volatile load of an aligned
        // word, which gives it as it was or as it is, and either is a number.
        unsafe {
            word.read_volatile()
        }
    })
}

#[cfg(all(target_arch = "riscv32", oer_profile))]
oer_soc_espressif_family_contracts_layout::zeroed_static! {
    /// Each hart's interrupted `ra` at its most recent interrupt entry,
    /// which the entry of every row stores right after it saved the interrupted
    /// registers (`RECORD_RA` in the trap assembly). In SRAM, which the
    /// entries reach without a cache.
    static INTERRUPTED_RA: [AtomicU32; HARTS] = zeroed in critical_bss "interrupted_ra";
}

/// The return address register of the code this hart's most recent
/// entry of a row interrupted, as the entry saved it; `None` on a hart
/// outside the chip facts' harts. Only an image of the class `profile`
/// records it.
///
/// A handler at the hart's highest bound level (the PC sampler's) reads
/// the `ra` of the code it interrupted: no other entry runs on this hart
/// between its own entry and its read. Below that level a higher entry
/// may have overwritten the word in between. In a leaf function (a memory
/// copy) the value names its caller's return address; elsewhere it may be
/// stale, the return address of the function's last call.
#[cfg(all(target_arch = "riscv32", oer_profile))]
pub fn interrupted_ra() -> Option<u32> {
    // ORDERING: Relaxed: this hart's own entry wrote the word, before this code by the program's
    // order.
    INTERRUPTED_RA
        .get(oer_portable_machine_riscv::hart_id())
        .map(|word| word.load(Ordering::Relaxed))
}

#[cfg(target_arch = "riscv32")]
include!(concat!(env!("OUT_DIR"), "/vector-tables.rs"));

#[cfg(target_arch = "riscv32")]
core::arch::global_asm!(
    // `RECORD_RA hart`, which the entry of every row runs right after
    // `TRAP_ENTER` (`vectors.s`): in an image of the class `profile` it stores the
    // interrupted `ra` into the hart's word of `INTERRUPTED_RA`, through
    // `t1`, which `TRAP_ENTER` saved; otherwise it assembles to nothing.
    // The words carry a stable name, which the stack analysis' entry check
    // allows the entries' stores into (`ENTRY_RECORD`).
    #[cfg(oer_profile)]
    ".global _runtime_interrupted_ra
    .type _runtime_interrupted_ra, @object
    .set _runtime_interrupted_ra, {interrupted_ra}
    .size _runtime_interrupted_ra, {ra_bytes}
    .macro RECORD_RA hart
    la t1, _runtime_interrupted_ra
    sw ra, \\hart*{ra_word}(t1)
    .endm",
    #[cfg(not(oer_profile))]
    ".macro RECORD_RA hart
    .endm",
    include_str!(concat!(env!("OUT_DIR"), "/vectors.s")),
    #[cfg(stack_paint)]
    include_str!(concat!(env!("OUT_DIR"), "/stack-paint.s")),
    #[cfg(not(stack_paint))]
    ".macro RUNTIME_STACKS_PAINT
    .endm",
    include_str!("vectors.s"),
    #[cfg(stack_paint)]
    paint = const depth::PAINT,
    mtvec_alignment = const crate::vectors::MTVEC_ALIGNMENT_BYTES,
    #[cfg(oer_profile)]
    interrupted_ra = sym INTERRUPTED_RA,
    #[cfg(oer_profile)]
    ra_word = const core::mem::size_of::<AtomicU32>(),
    #[cfg(oer_profile)]
    ra_bytes = const core::mem::size_of::<[AtomicU32; HARTS]>(),
    frame_bytes = const crate::trap::TRAP_FRAME_BYTES,
    exception_frames = const crate::trap::MAX_EXCEPTION_FRAMES,
    frame_ra = const core::mem::offset_of!(crate::trap::TrapFrame, ra),
    frame_t0 = const core::mem::offset_of!(crate::trap::TrapFrame, t0),
    frame_t1 = const core::mem::offset_of!(crate::trap::TrapFrame, t1),
    frame_t2 = const core::mem::offset_of!(crate::trap::TrapFrame, t2),
    frame_t3 = const core::mem::offset_of!(crate::trap::TrapFrame, t3),
    frame_t4 = const core::mem::offset_of!(crate::trap::TrapFrame, t4),
    frame_t5 = const core::mem::offset_of!(crate::trap::TrapFrame, t5),
    frame_t6 = const core::mem::offset_of!(crate::trap::TrapFrame, t6),
    frame_a0 = const core::mem::offset_of!(crate::trap::TrapFrame, a0),
    frame_a1 = const core::mem::offset_of!(crate::trap::TrapFrame, a1),
    frame_a2 = const core::mem::offset_of!(crate::trap::TrapFrame, a2),
    frame_a3 = const core::mem::offset_of!(crate::trap::TrapFrame, a3),
    frame_a4 = const core::mem::offset_of!(crate::trap::TrapFrame, a4),
    frame_a5 = const core::mem::offset_of!(crate::trap::TrapFrame, a5),
    frame_a6 = const core::mem::offset_of!(crate::trap::TrapFrame, a6),
    frame_a7 = const core::mem::offset_of!(crate::trap::TrapFrame, a7),
    frame_outermost = const core::mem::offset_of!(crate::trap::TrapFrame, outermost),
    frame_mstatus = const core::mem::offset_of!(crate::trap::TrapFrame, mstatus),
    frame_sp = const core::mem::offset_of!(crate::trap::TrapFrame, sp),
    frame_mepc = const core::mem::offset_of!(crate::trap::TrapFrame, mepc),
    frame_mcause = const core::mem::offset_of!(crate::trap::TrapFrame, mcause),
    frame_mintthresh = const core::mem::offset_of!(crate::trap::TrapFrame, mintthresh),
    frame_tcontrol = const core::mem::offset_of!(crate::trap::TrapFrame, tcontrol),
    frame_mtval = const core::mem::offset_of!(crate::trap::TrapFrame, mtval),
    fs = const status::FS_MASK,
    mie = const status::MIE,
    mintthresh = const clic::MINTTHRESH,
    tcontrol = const trigger::TCONTROL,
    mte = const trigger::TCONTROL_MTE,
    mpte_shift = const tcontrol::MPTE_SHIFT,
);
