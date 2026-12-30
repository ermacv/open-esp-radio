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
/// fn leaves<T: Send>() {}
/// leaves::<oer_portable_machine_riscv::HartCycles>();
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

    fn add(row: usize, at: usize, more: u32) {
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
        let told = row.each_ref().map(|count| count.load(Relaxed));
        if at == 3 {
            WORDS[3][26].store(0, Relaxed);
        }
        (at as u8, told)
    }

    #[expect(unsafe_code, reason = "a measure")]
    #[unsafe(link_section = ".critical.data.passes")]
    static GAVE: AtomicU32 = AtomicU32::new(0);

    /// A thing happened, on either hart.
    pub fn tick(at: usize) {
        if let Some(count) = WORDS[3].get(at) {
            count.fetch_add(1, Relaxed);
        }
    }

    #[expect(unsafe_code, reason = "a measure")]
    #[unsafe(link_section = ".critical.data.passes")]
    static HELD: AtomicU32 = AtomicU32::new(0);

    /// The network has something that it was not told of.
    pub fn held() {
        HELD.store(1, Relaxed);
    }

    /// It is told of what was held, if anything was.
    pub fn told() {
        if HELD.load(Relaxed) != 0 {
            HELD.store(0, Relaxed);
            tick(10);
        }
    }

    /// When the last chain ended, by the handler, and whether a unit was taken from the ring since. Zero: none waits.
    #[expect(unsafe_code, reason = "a measure")]
    #[unsafe(link_section = ".critical.data.passes")]
    static ENDED: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

    /// A chain ended: the handler's word.
    pub fn chain_ended() {
        ENDED[1].store(0, Relaxed);
        ENDED[0].store((crate::cycle64().count() as u32) | 1, Relaxed);
    }

    /// The engine took a received unit.
    pub fn unit_taken() {
        ENDED[1].store(1, Relaxed);
    }

    /// A chain starts. Row 3: 12 so many, 13 their microseconds, 16 to 19 by under 32, 128, 512 us and more; 14, 15 and
    /// 20 to 23 the same of those with a unit taken since the end.
    pub fn chain_started() {
        let from = ENDED[0].load(Relaxed);
        if from == 0 {
            return;
        }
        ENDED[0].store(0, Relaxed);
        let us = (crate::cycle64().count() as u32).wrapping_sub(from) / 320;
        let with = (ENDED[1].load(Relaxed) & 1) as usize;
        add(3, 12 + 2 * with, 1);
        add(3, 13 + 2 * with, us);
        let long = match us {
            0..32 => 0,
            32..128 => 1,
            128..512 => 2,
            _ => 3,
        };
        add(3, 16 + 4 * with + long, 1);
    }

    /// The ring was shut: 24 so many times, 25 for so many microseconds in all.
    pub fn ring_opened(us: u32) {
        add(3, 24, 1);
        add(3, 25, us);
    }
    /// It was opened for a pass, for it was shut long: whose hart it was then, of row 2 from 16 on; by what it was shut,
    /// 26 the units that the network had not read, 27 its room.
    pub fn ring_guarded(tag: usize, by_room: bool) {
        add(3, 3, 1);
        add(2, 16 + tag, 1);
        add(2, 26 + usize::from(by_room), 1);
    }
    /// Who had the hart since it was shut, in microseconds: row 1 from 16 on, and 26 the whole.
    pub fn ring_waited_for(tag: usize, us: u32) {
        add(1, 16 + tag, us);
    }

    /// The longest poll of the program, of 26, and the sum of them, of 27: both in 16 cycles.
    pub fn program_polled(cycles: u32) {
        let took = cycles / 16;
        add(3, 27, took);
        let most = &WORDS[3][26];
        most.store(most.load(Relaxed).max(took), Relaxed);
    }

    /// The network was given a received frame: 28 lent, 29 copied.
    pub fn gives(copied: bool) {
        GAVE.fetch_add(1, Relaxed);
        add(3, 28 + usize::from(copied), 1);
    }

    /// The engine took an answer.
    pub fn takes() {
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
        // The passes and their time by the frames that they gave the network.
        let gave = GAVE.swap(0, Relaxed).min(31) as usize;
        add(1, gave, took / 16);
        add(2, gave, 1);
        let _ = cause;
        crate::trial::level_ran(took);
        #[cfg(any())]
        add(1, cause as usize, took / 16);
        #[cfg(any())]
        if cause & 12 != 0 {
            add(2, NOW[1].load(Relaxed).min(31) as usize, 1);
        }
    }
}

/// MEASURE, 770/7: the ring is shut and opened by the network's word, over two contexts.
#[cfg(target_arch = "riscv32")]
pub mod trial {
    use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

    /// The network has not read all that the radio gave it.
    const UNREAD: usize = 0;
    /// It has no room for more.
    const SHUT: usize = 1;
    /// When the first of the two came, in cycles.
    const SINCE: usize = 2;
    /// The units that this round may take from the ring yet.
    const QUOTA: usize = 3;
    /// The ring is open again, and the level was not told.
    const TELLS: usize = 4;
    /// When the ring was last looked into by the guard, or was shut.
    const GUARDED: usize = 5;
    /// Whose poll runs, when it began, and what the level had run then.
    const TAG: usize = 6;
    const BEGAN: usize = 7;
    const LEVEL: usize = 8;
    const TAGS: usize = 9;

    #[expect(unsafe_code, reason = "a measure")]
    #[unsafe(link_section = ".critical.data.trial")]
    static WORDS: [AtomicU32; 9] = [const { AtomicU32::new(0) }; 9];
    /// What each ran: 0 nobody, 1 the network, 2 the program, 3 to 5 the radio's tasks, 6 the standing, 7 the console,
    /// 8 the level; and the same as the ring was shut.
    #[expect(unsafe_code, reason = "a measure")]
    #[unsafe(link_section = ".critical.data.trial")]
    static RAN: [[AtomicU32; TAGS]; 2] = [const { [const { AtomicU32::new(0) }; TAGS] }; 2];

    fn get(at: usize) -> u32 {
        WORDS[at].load(Relaxed)
    }
    fn set(at: usize, to: u32) {
        WORDS[at].store(to, Relaxed);
    }
    fn now() -> u32 {
        crate::cycle64().count() as u32
    }
    /// What `tag` ran until now.
    fn ran(tag: usize) -> u32 {
        let whole = RAN[0][tag].load(Relaxed);
        if tag != 0 && tag == get(TAG) as usize {
            let level = RAN[0][8].load(Relaxed).wrapping_sub(get(LEVEL));
            whole.wrapping_add(now().wrapping_sub(get(BEGAN)).saturating_sub(level))
        } else {
            whole
        }
    }

    pub fn polls(tag: usize) {
        set(LEVEL, RAN[0][8].load(Relaxed));
        set(BEGAN, now());
        set(TAG, tag as u32);
    }
    pub fn polled(tag: usize) {
        let all = ran(tag);
        set(TAG, 0);
        RAN[0][tag].store(all, Relaxed);
    }
    pub fn level_ran(cycles: u32) {
        RAN[0][8].store(RAN[0][8].load(Relaxed).wrapping_add(cycles), Relaxed);
    }

    /// Whether a unit may be taken from the ring.
    pub fn takes() -> bool {
        get(UNREAD) == 0 && get(SHUT) == 0
    }
    fn shuts(by: usize) {
        if takes() {
            let now = now();
            set(SINCE, now);
            set(GUARDED, now);
            for tag in 0..TAGS {
                RAN[1][tag].store(ran(tag), Relaxed);
            }
        }
        set(by, 1);
    }
    fn opens(by: usize) {
        if get(by) != 0 {
            set(by, 0);
            if takes() {
                set(TELLS, 1);
                crate::passes::ring_opened(now().wrapping_sub(get(SINCE)) / 320);
            }
        }
    }

    /// The radio gave the network a unit.
    pub fn gave() {
        shuts(UNREAD);
    }
    /// The network found the lane empty.
    pub fn read_all() {
        opens(UNREAD);
    }
    /// What the socket's lane and the pool have free.
    pub fn room(cells: usize, free: usize, blocks: usize) {
        if get(SHUT) != 0 {
            if free * 4 >= cells * 3 && blocks >= 16 {
                opens(SHUT);
            }
        } else if free * 4 <= cells || blocks <= 8 {
            shuts(SHUT);
        }
    }
    /// Whether the level is to be told now that the ring is open.
    pub fn tells() -> bool {
        let tells = get(TELLS) != 0;
        set(TELLS, 0);
        tells
    }

    /// A receive round begins, and so many units wait for the network: none is taken behind them, and else as many as
    /// the network has room for once it read all, eight lent and four copied.
    pub fn round(waiting: usize) {
        set(QUOTA, if waiting == 0 { 12 } else { 0 });
    }
    /// Take one of the round's units.
    pub fn stages() -> bool {
        let left = get(QUOTA);
        set(QUOTA, left.saturating_sub(1));
        left != 0
    }

    /// Shut for 10 ms: one pass takes all the same.
    pub fn guard() -> bool {
        let long = !takes() && now().wrapping_sub(get(GUARDED)) >= 3_200_000;
        if long {
            crate::passes::ring_guarded((get(TAG) as usize).min(8), get(SHUT) != 0);
            crate::passes::ring_waited_for(10, now().wrapping_sub(get(GUARDED)) / 320);
            for tag in 1..TAGS {
                let ran = ran(tag);
                let since = ran.wrapping_sub(RAN[1][tag].load(Relaxed));
                crate::passes::ring_waited_for(tag, since / 320);
                RAN[1][tag].store(ran, Relaxed);
            }
            set(GUARDED, now());
        }
        long
    }
}
