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

/// A measure: the cycles and the instructions of each step.
#[cfg(target_arch = "riscv32")]
pub mod steps {
    use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
    #[expect(
        unsafe_code,
        reason = "a measure: beside the code that runs without the cache"
    )]
    #[unsafe(link_section = ".critical.bss.steps_of_ring")]
    pub static STEPS_OF_RING: [[AtomicU32; 2]; 16] =
        [const { [const { AtomicU32::new(0) }; 2] }; 16];
    /// Of the MAC: the primary channel's busy microseconds, what it heard, the queue's words.
    const WORDS: [u32; 14] = [
        0x2010_4e2c,
        0x2010_430c,
        0x2010_4360,
        0x2010_4364,
        0x2010_4370,
        0x2010_4380,
        0x2010_4384,
        0x2010_438c,
        0x2010_435c,
        0x2010_4cac,
        0x2010_4d6c,
        0x2010_4d5c,
        0x2010_4d4c,
        0x2010_4d3c,
    ];
    #[expect(
        unsafe_code,
        reason = "a measure: words that the facts call read-only or plain"
    )]
    fn word(at: usize) -> u32 {
        // SAFETY: a read of a word of the MAC, whose clock runs while a chain is out.
        WORDS.get(at).map_or(0, |at| unsafe {
            core::ptr::read_volatile(*at as *const u32)
        })
    }
    static BEGAN: [AtomicU32; 15] = [const { AtomicU32::new(0) }; 15];
    /// The longest chains: each its time at the MAC in us, and by how much each word moved in it; of
    /// the queue's words how they stood at its middle look.
    pub static LONGEST: [[AtomicU32; 15]; 6] = [const { [const { AtomicU32::new(0) }; 15] }; 6];
    /// All chains: their number, their time, the channel's busy time in them.
    pub static ALL: [AtomicU32; 6] = [const { AtomicU32::new(0) }; 6];
    pub fn chain_begins() {
        for (at, of) in BEGAN.iter().enumerate() {
            of.store(
                if at == 14 {
                    crate::cycle32().count() | 1
                } else {
                    word(at)
                },
                Relaxed,
            );
        }
    }
    pub fn chain_ends() {
        let Some(began) = BEGAN
            .get(14)
            .map(|of| of.swap(0, Relaxed))
            .filter(|at| *at != 0)
        else {
            return;
        };
        let us = crate::cycle32().count().wrapping_sub(began) / 320;
        let moved = |at: usize| {
            let (was, is) = (BEGAN.get(at).map_or(0, |of| of.load(Relaxed)), word(at));
            if at < 9 {
                is.wrapping_sub(was)
            } else {
                is ^ was
            }
        };
        let busy = moved(0);
        let long = usize::from(us > 2_000);
        for (at, add) in [1, us, busy].into_iter().enumerate() {
            if let Some(of) = ALL.get(long * 3 + at) {
                of.fetch_add(add, Relaxed);
            }
        }
        let of = |row: &[AtomicU32; 15]| row.first().map_or(0, |us| us.load(Relaxed));
        if let Some(row) = LONGEST
            .iter()
            .min_by_key(|row| of(row))
            .filter(|row| of(row) < us)
        {
            for (at, place) in row.iter().enumerate() {
                place.store(if at == 0 { us } else { moved(at - 1) }, Relaxed);
            }
        }
    }
    /// The last events of a relay: the time in us, shifted by four, and what it was: 0, 1 a frame of
    /// that way came to the network; 2, 3 the network wrote one; 4 it dropped one; 5 the engine
    /// published a chain; 8, 9 a turn ended with no chain out and nothing, something to publish;
    /// 10, 11 a chain was settled as acknowledged, as not; 12, 13 the MAC said of a timeout, of
    /// another end; 14 of a received frame; 15 the network was given a buffer.
    const EVENTS: usize = 128;
    static LAST: [AtomicU32; EVENTS] = [const { AtomicU32::new(0) }; EVENTS];
    static AT: AtomicU32 = AtomicU32::new(0);
    static DEEP: AtomicU32 = AtomicU32::new(0);
    /// What `LAST` held as the queue was deepest.
    pub static KEPT: [AtomicU32; EVENTS] = [const { AtomicU32::new(0) }; EVENTS];
    #[inline(never)]
    pub fn event(what: u32, deep: usize) {
        let at = AT.fetch_add(1, Relaxed) as usize % EVENTS;
        if let Some(of) = LAST.get(at) {
            of.store((crate::cycle32().count() / 320) << 4 | what, Relaxed);
        }
        match what {
            5 => chain_begins(),
            13 => chain_ends(),
            _ => {}
        }
        if deep >= 4 && deep as u32 > DEEP.load(Relaxed) {
            DEEP.store(deep as u32, Relaxed);
            for (n, kept) in KEPT.iter().enumerate() {
                if let Some(of) = LAST.get((at + 1 + n) % EVENTS) {
                    kept.store(of.load(Relaxed), Relaxed);
                }
            }
        }
    }
    #[inline(always)]
    pub fn begin() -> (u32, u32) {
        (crate::cycle32().count(), crate::instret32())
    }
    #[inline(always)]
    pub fn end(at: usize, (cycles, instructions): (u32, u32)) {
        let (c, i) = begin();
        if let Some([of, ins]) = STEPS_OF_RING.get(at) {
            of.fetch_add(c.wrapping_sub(cycles), Relaxed);
            ins.fetch_add(i.wrapping_sub(instructions), Relaxed);
        }
    }
}
/// The same on a computer: nothing.
#[cfg(not(target_arch = "riscv32"))]
pub mod steps {
    pub fn begin() {}
    pub fn end(_: usize, (): ()) {}
}
