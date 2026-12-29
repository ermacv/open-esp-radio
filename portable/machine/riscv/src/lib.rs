#![expect(clippy::cast_possible_truncation, reason = "761/6")]
#![no_std]

//! Architectural RISC-V instructions and constants: CSR access, local interrupt
//! admission, waits, barriers, and the definitions firmware and analysis share.
//!
//! The crate holds architectural definitions and instructions, with no chip parameter (a chip's
//! interrupt-line count or trigger budget lives with the chip). CSR numbers
//! are `u16` for decoders and `const` operands of `asm!` and `global_asm!`;
//! register values are `usize` (XLEN). A CSR field is its start and width,
//! named with their chapter; its mask, or a value in its place, is a
//! `const` placed by that geometry (`oer_portable_values_bounded::bits`), and the
//! assembly takes the same constants as `const` operands.

/// Machine-level CSRs of the privileged architecture.
pub mod machine {
    use oer_portable_values_bounded::bits::Usize;

    /// `mscratch`.
    ///
    /// SOURCE: RISC-V Privileged Architecture, "Machine-Mode Scratch Register
    /// (mscratch)" and the CSR address map (Table "Currently allocated RISC-V
    /// machine-level CSR addresses").
    pub const MSCRATCH: u16 = 0x340;

    /// `mstatus`.
    ///
    /// SOURCE: RISC-V Privileged Architecture, CSR address map (`mstatus`
    /// 0x300).
    pub const MSTATUS: u16 = 0x300;

    /// `mtvec`: the trap vector base and mode (mode 3 selects the CLIC).
    ///
    /// SOURCE: RISC-V Privileged Architecture, CSR address map (`mtvec`
    /// 0x305); RISC-V CLIC specification, "mtvec" (mode `0b11`).
    pub const MTVEC: u16 = 0x305;

    /// `mepc`: the pc a trap return resumes.
    ///
    /// SOURCE: RISC-V Privileged Architecture, CSR address map (`mepc`
    /// 0x341).
    pub const MEPC: u16 = 0x341;

    /// `mcause`: the trap's cause; under the CLIC it also holds the
    /// interrupted level (`mpil`), which a trap return restores.
    ///
    /// SOURCE: RISC-V Privileged Architecture, CSR address map (`mcause`
    /// 0x342); RISC-V CLIC specification, "mcause" (`mpil`, `mpie`, `mpp`).
    pub const MCAUSE: u16 = 0x342;

    /// `mtvec.MODE`, bits 1:0: the trap vector mode.
    ///
    /// SOURCE: RISC-V Privileged Architecture, "Machine Trap-Vector Base-Address
    /// Register (mtvec)" (`MODE`, bits 1:0); RISC-V CLIC specification,
    /// "mtvec" (mode `0b11`).
    pub const MTVEC_MODE_START: u32 = 0;
    /// The width of `mtvec.MODE`.
    pub const MTVEC_MODE_WIDTH: u32 = 2;
    /// `mtvec.MODE`'s mask.
    pub const MTVEC_MODE: usize = Usize::<MTVEC_MODE_WIDTH>::ONES.place::<MTVEC_MODE_START>(0);

    /// `mtvec` mode 3, CLIC mode, in its place.
    ///
    /// SOURCE: RISC-V CLIC specification, "mtvec" (mode `0b11`).
    pub const MTVEC_CLIC_MODE: usize =
        Usize::<MTVEC_MODE_WIDTH>::constant::<0b11>().place::<MTVEC_MODE_START>(0);

    /// The floating-point CSRs, numbered consecutively.
    ///
    /// SOURCE: RISC-V Unprivileged ISA, "Floating-Point Control and Status
    /// Register" (`fflags` 0x001, `frm` 0x002, `fcsr` 0x003).
    pub mod float {
        /// `fflags`: accrued exception flags.
        pub const FFLAGS: u16 = 0x001;
        /// `fcsr`: `frm` and `fflags` together.
        pub const FCSR: u16 = 0x003;
    }

    /// `mstatus` bits.
    pub mod status {
        use oer_portable_values_bounded::bits::Usize;

        /// `mstatus.MIE`, bit 3: machine-mode global interrupt enable.
        ///
        /// SOURCE: RISC-V Privileged Architecture, "Machine Status Registers
        /// (mstatus and mstatush)".
        pub const MIE_START: u32 = 3;
        /// The width of `mstatus.MIE`.
        pub const MIE_WIDTH: u32 = 1;
        /// `mstatus.MIE`'s mask.
        pub const MIE: usize = Usize::<MIE_WIDTH>::ONES.place::<MIE_START>(0);

        /// `mstatus.FS`, bits 14:13: the floating-point unit's state (off,
        /// initial, clean, dirty).
        ///
        /// SOURCE: RISC-V Privileged Architecture, "Extension Context
        /// Status in mstatus Register" (`FS` field).
        pub const FS_START: u32 = 13;
        /// The width of `mstatus.FS`.
        pub const FS_WIDTH: u32 = 2;
        /// `mstatus.FS`'s mask: all bits set is dirty, and the mask selects
        /// the field.
        pub const FS_MASK: usize = Usize::<FS_WIDTH>::ONES.place::<FS_START>(0);
    }
}

/// Core-Local Interrupt Controller CSRs and typed line encodings.
pub mod clic;

mod hart;
pub use hart::{OnHart, OtherHart};

/// The cycle counter of the hart that reads it (`mcycle`).
///
/// Each hart has its own, so a reading of it does not leave its hart, by its
/// type; the spans do, for one clock drives them both where a chip has it so.
///
/// ```compile_fail,E0277
/// fn leaves<T: Send>(_: T) {}
/// leaves(oer_portable_values_counter::Reading::<oer_portable_machine_riscv::HartCycles>::new(0));
/// ```
///
/// SOURCE: RISC-V Privileged Architecture, "Hardware Performance Monitor":
/// `mcycle` counts the cycles of the hart it belongs to.
pub struct HartCycles(core::marker::PhantomData<*const ()>);

/// The debug-trigger module's CSRs and the `mcontrol` trigger encoding.
pub mod trigger {
    use oer_portable_values_bounded::bits::Usize;

    /// `tselect`: selects the trigger the other trigger CSRs address.
    ///
    /// SOURCE: RISC-V Debug Specification (Sdtrig), "Trigger Select Register
    /// (tselect, at 0x7a0)".
    pub const TSELECT: u16 = 0x7a0;

    /// `tdata1`: the selected trigger's type and control.
    ///
    /// SOURCE: RISC-V Debug Specification (Sdtrig), "Trigger Data 1 (tdata1,
    /// at 0x7a1)".
    pub const TDATA1: u16 = 0x7a1;

    /// `tdata2`: the selected trigger's first data word (`mcontrol`: the
    /// address).
    ///
    /// SOURCE: RISC-V Debug Specification (Sdtrig), "Trigger Data 2 (tdata2,
    /// at 0x7a2)".
    pub const TDATA2: u16 = 0x7a2;

    /// `tdata3`: the selected trigger's third data word.
    ///
    /// SOURCE: RISC-V Debug Specification (Sdtrig), "Trigger Data 3 (tdata3,
    /// at 0x7a3)".
    pub const TDATA3: u16 = 0x7a3;

    /// `tcontrol`: machine-mode trigger enable state.
    ///
    /// SOURCE: RISC-V Debug Specification (Sdtrig), "Trigger Control
    /// (tcontrol, at 0x7a5)".
    pub const TCONTROL: u16 = 0x7a5;

    /// `tcontrol.mte`, bit 3: triggers fire in machine mode.
    ///
    /// SOURCE: RISC-V Debug Specification (Sdtrig), "Trigger Control
    /// (tcontrol, at 0x7a5)", field `mte`.
    pub const TCONTROL_MTE_START: u32 = 3;
    /// `tcontrol.mte`'s mask: one bit.
    pub const TCONTROL_MTE: usize = Usize::<1>::ONES.place::<TCONTROL_MTE_START>(0);

    /// `tcontrol.mpte`, bit 7: `mte` before the last trap into machine
    /// mode, which a trap sets from `mte` and `mret` copies back.
    ///
    /// SOURCE: RISC-V Debug Specification (Sdtrig), "Trigger Control
    /// (tcontrol, at 0x7a5)", field `mpte`.
    pub const TCONTROL_MPTE_START: u32 = 7;
    /// `tcontrol.mpte`'s mask: one bit.
    pub const TCONTROL_MPTE: usize = Usize::<1>::ONES.place::<TCONTROL_MPTE_START>(0);

    /// Fields of `tdata1` for an address/data match trigger (`mcontrol`).
    pub mod mcontrol {
        use oer_portable_values_bounded::bits::Usize;

        /// `mcontrol.m`, bit 6: the trigger fires in machine mode.
        ///
        /// SOURCE: RISC-V Debug Specification (Sdtrig), "Match Control
        /// (mcontrol, at 0x7a1)", field `m`.
        pub const M_START: u32 = 6;
        /// `mcontrol.m`'s mask: one bit.
        pub const M: usize = Usize::<1>::ONES.place::<M_START>(0);

        /// `mcontrol.store`, bit 1: the trigger fires on a store address.
        ///
        /// SOURCE: RISC-V Debug Specification (Sdtrig), "Match Control
        /// (mcontrol, at 0x7a1)", field `store`.
        pub const STORE_START: u32 = 1;
        /// `mcontrol.store`'s mask: one bit.
        pub const STORE: usize = Usize::<1>::ONES.place::<STORE_START>(0);

        /// `mcontrol.match`, bits 10:7: how `tdata2` is compared.
        ///
        /// SOURCE: RISC-V Debug Specification (Sdtrig), "Match Control
        /// (mcontrol, at 0x7a1)", field `match`.
        pub const MATCH_START: u32 = 7;
        /// The width of `mcontrol.match`.
        pub const MATCH_WIDTH: u32 = 4;
        /// `mcontrol.match` value 1 in its place: `tdata2` is a naturally
        /// aligned power-of-two region (NAPOT) with the size in its
        /// trailing ones.
        ///
        /// SOURCE: RISC-V Debug Specification (Sdtrig), "Match Control
        /// (mcontrol, at 0x7a1)", field `match`, value 1.
        pub const MATCH_NAPOT: usize =
            Usize::<MATCH_WIDTH>::constant::<1>().place::<MATCH_START>(0);

        /// `tdata1.dmode`, bit XLEN-5 (27 on RV32): only debug mode may
        /// write the trigger; machine-mode writes are ignored. A connected
        /// debugger that owns the trigger sets it.
        ///
        /// SOURCE: RISC-V Debug Specification (Sdtrig), "Trigger Data 1
        /// (tdata1, at 0x7a1)", field `dmode`.
        pub const DMODE_START: u32 = usize::BITS - 5;
        /// `tdata1.dmode`'s mask: one bit.
        pub const DMODE: usize = Usize::<1>::ONES.place::<DMODE_START>(0);
    }
}

#[cfg(target_arch = "riscv32")]
#[expect(unsafe_code, reason = "architectural CSR and wait instructions")]
mod instructions;
#[cfg(target_arch = "riscv32")]
pub use instructions::*;

/// Order every device-memory access before this call against every one
/// after it: the fence a driver places at a hardware ownership boundary.
#[inline]
pub fn fence() {
    #[cfg(target_arch = "riscv32")]
    #[expect(unsafe_code, reason = "an ordering instruction")]
    // SAFETY: the instruction only orders memory and device accesses; it
    // reads and writes no memory and changes no register Rust relies on.
    unsafe {
        core::arch::asm!("fence iorw, iorw", options(nostack, preserves_flags))
    }
    #[cfg(not(target_arch = "riscv32"))]
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
}

/// Order every memory write before this call against every device output
/// after it (`fence w, o`): a producer's published facts or payload before
/// the device write that announces them (a software interrupt's raise).
/// Without the `o` bit no memory fence orders an MMIO store.
///
/// SOURCE: RISC-V Unprivileged ISA, FENCE (predecessor and successor sets
/// I, O, R, W; device accesses order only through I and O).
#[inline(always)]
pub fn fence_w_o() {
    #[cfg(target_arch = "riscv32")]
    #[expect(unsafe_code, reason = "an ordering instruction")]
    // SAFETY: the instruction only orders memory writes before device
    // outputs; it reads and writes no memory and changes no register Rust
    // relies on. Without `nomem` it is also a compiler barrier.
    unsafe {
        core::arch::asm!("fence w, o", options(nostack, preserves_flags))
    }
    #[cfg(not(target_arch = "riscv32"))]
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
}

/// Order every device output before this call against every memory access
/// after it (`fence o, rw`): a consumer's lowering of its software
/// interrupt before it reads the facts the raises announced.
///
/// SOURCE: RISC-V Unprivileged ISA, FENCE (predecessor and successor sets).
#[inline(always)]
pub fn fence_o_rw() {
    #[cfg(target_arch = "riscv32")]
    #[expect(unsafe_code, reason = "an ordering instruction")]
    // SAFETY: the instruction only orders device outputs before memory
    // accesses; it reads and writes no memory and changes no register Rust
    // relies on. Without `nomem` it is also a compiler barrier.
    unsafe {
        core::arch::asm!("fence o, rw", options(nostack, preserves_flags))
    }
    #[cfg(not(target_arch = "riscv32"))]
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::{machine, trigger};

    /// Each field's mask or value in place, against the bits its chapter
    /// gives.
    #[test]
    fn each_csr_field_lies_at_its_chapter_s_bits() {
        assert_eq!(machine::status::MIE, 0b1000);
        assert_eq!(machine::status::FS_MASK, 0b110_0000_0000_0000);
        assert_eq!(machine::MTVEC_MODE, 0b11);
        assert_eq!(machine::MTVEC_CLIC_MODE, 0b11);
        assert_eq!(trigger::TCONTROL_MTE, 0b1000);
        assert_eq!(trigger::TCONTROL_MPTE, 0b1000_0000);
        assert_eq!(trigger::mcontrol::M, 0b100_0000);
        assert_eq!(trigger::mcontrol::STORE, 0b10);
        assert_eq!(trigger::mcontrol::MATCH_NAPOT, 0b000_1000_0000);
        // XLEN - 5: bit 27 on RV32, bit 59 on a 64-bit host.
        assert_eq!(trigger::mcontrol::DMODE, 1 << (usize::BITS - 5));
    }
}

/// A measure: the passes of the radio's level by what woke them, and what each took.
#[cfg(target_arch = "riscv32")]
pub mod passes {
    use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

    /// A table a row.
    type Row = [AtomicU32; 32];
    const ROW: Row = [const { AtomicU32::new(0) }; 32];

    /// The passes by their mask; their time, in 16 cycles; the passes that an answer or a raise woke, by
    /// the answers they took; and the counts of single things.
    #[expect(unsafe_code, reason = "a measure")]
    #[unsafe(link_section = ".critical.data.passes")]
    pub static WORDS: [Row; 4] = [ROW; 4];
    #[expect(unsafe_code, reason = "a measure")]
    #[unsafe(link_section = ".critical.data.passes")]
    static NOW: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

    fn add(_row: usize, _at: usize, _more: u32) {}

    /// 0: only what is told is taken; 1: best effort waits for its buffers. In turn, a second each.
    #[expect(unsafe_code, reason = "a measure")]
    #[unsafe(link_section = ".critical.data.passes")]
    static WAY: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];

    /// Whether best effort waits now.
    pub fn waits() -> bool {
        WAY[0].load(Relaxed) != 0
    }

    /// A chain starts: it is of the way that gathered it, and the next may be of the other.
    fn starts_by_turns() {
        let now = crate::cycle64().count() as u32;
        let way = WAY[0].load(Relaxed);
        WAY[1].store(way, Relaxed);
        put(
            2,
            16 * way as usize + 12,
            now.wrapping_sub(WAY[3].load(Relaxed)) / 320,
        );
        WAY[3].store(now, Relaxed);
        if now.wrapping_sub(WAY[2].load(Relaxed)) > 320_000_000 {
            WAY[2].store(now, Relaxed);
            WAY[0].store(way ^ 1, Relaxed);
        }
    }

    /// An aggregate of `went` frames ended: which of its places were not acknowledged.
    pub fn settled(went: u32, missed: u64, answered: bool, delivered: u32) {
        let way = WAY[1].load(Relaxed) as usize & 1;
        let of = 16 * way;
        put(2, of + 11, delivered);
        if went < 29 {
            return put(2, of + 13, 1);
        }
        put(2, of, 1);
        if !answered {
            return put(2, of + 4, 1);
        }
        if missed == 0 {
            return put(2, of + 1, 1);
        }
        put(2, of + 2, missed.count_ones());
        put(2, of + 3, 1);
        let runs = (missed & !(missed << 1)).count_ones();
        let tail = missed >> (went - 1) & 1 != 0;
        let head = missed & 1 != 0;
        if runs > 1 {
            put(2, of + 8, 1);
            put(2, of + 15, missed.count_ones());
        } else if tail {
            put(2, of + 5, 1);
        } else if head {
            put(2, of + 9, 1);
        } else if missed.count_ones() == 1 {
            put(2, of + 6, 1);
        } else {
            put(2, of + 7, 1);
        }
        if missed.count_ones() >= went / 2 {
            put(2, of + 14, 1);
        }
        for at in 0..32 {
            put(way, at, (missed >> at & 1) as u32);
        }
    }

    fn put(row: usize, at: usize, more: u32) {
        if let Some(count) = WORDS.get(row).and_then(|row| row.get(at)) {
            count.store(count.load(Relaxed).wrapping_add(more), Relaxed);
        }
    }

    /// A thing happened.
    pub fn count(at: usize) {
        add(3, at, 1);
    }

    /// The network had this for the pass: 4 an answer, 8 a mark.
    pub fn cause(bits: u32) {
        NOW[0].store(NOW[0].load(Relaxed) | bits, Relaxed);
    }

    /// The next row to be told, and which it is.
    pub fn next() -> (u8, [u32; 32]) {
        #[expect(unsafe_code, reason = "a measure")]
        #[unsafe(link_section = ".critical.data.passes")]
        static ROWS: AtomicU32 = AtomicU32::new(0);
        let at = ROWS.load(Relaxed) & 3;
        ROWS.store(at.wrapping_add(1), Relaxed);
        let row = WORDS.get(at as usize).unwrap_or(&WORDS[0]);
        (at as u8, row.each_ref().map(|count| count.load(Relaxed)))
    }

    /// Best effort begins to wait, its air free: 8 on by 512 us, the last what is longer than 11 ms.
    #[expect(unsafe_code, reason = "a measure")]
    #[unsafe(link_section = ".critical.data.passes")]
    static HELD: AtomicU32 = AtomicU32::new(0);

    pub fn holds() {
        if HELD.load(Relaxed) == 0 {
            HELD.store(crate::cycle64().count() as u32 | 1, Relaxed);
        }
    }

    /// A chain went.
    pub fn went() {
        starts_by_turns();
        let since = HELD.swap(0, Relaxed);
        if since != 0 {
            let us = (crate::cycle64().count() as u32).wrapping_sub(since) / 320;
            add(3, 8 + (us / 512).min(22) as usize, 1);
            if let Some(longest) = WORDS[3].get(31) {
                longest.store(longest.load(Relaxed).max(us), Relaxed);
            }
        }
    }

    /// Answers written, told and taken, each counted for good.
    #[expect(unsafe_code, reason = "a measure")]
    #[unsafe(link_section = ".critical.data.passes")]
    static ANSWERS: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

    pub fn writes() {
        ANSWERS[0].fetch_add(1, Relaxed);
    }

    pub fn tells() {
        ANSWERS[1].store(
            ANSWERS[0].load(Relaxed),
            core::sync::atomic::Ordering::SeqCst,
        );
    }

    /// Whether an answer that was told is not taken.
    pub fn lies_told() -> bool {
        waits() || ANSWERS[1].load(core::sync::atomic::Ordering::SeqCst) != ANSWERS[2].load(Relaxed)
    }

    /// The engine took an answer.
    pub fn takes() {
        ANSWERS[2].fetch_add(1, Relaxed);
        NOW[1].store(NOW[1].load(Relaxed).wrapping_add(1), Relaxed);
    }

    /// A pass begins.
    pub fn begins() {
        NOW[0].store(0, Relaxed);
        NOW[1].store(0, Relaxed);
        NOW[2].store(crate::cycle64().count() as u32, Relaxed);
    }

    /// It ends, the port's facts and the air beside the network's causes.
    pub fn ends(port: u32) {
        let cause = (NOW[0].load(Relaxed) | port) & 31;
        let took = (crate::cycle64().count() as u32).wrapping_sub(NOW[2].load(Relaxed));
        add(0, cause as usize, 1);
        add(1, cause as usize, took / 16);
        if cause & 12 != 0 {
            add(2, NOW[1].load(Relaxed).min(31) as usize, 1);
        }
    }
}
