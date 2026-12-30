//! Both harts write the whole PSRAM and read it back, the program's own place among it.
//!
//! The code, the data and both task stacks of the program lie in that memory. So the pass is
//! a routine in the SRAM that has no stack, with each hart's interrupts masked and its stack's
//! guard off, and what it leaves lies in the SRAM too. The memory behind the program comes
//! first: each hart writes a half, the other hart's half is what it reads. Where that was
//! right, the program is copied there, the copy compared, its own place written and read the
//! same way, and the program copied back.
//!
//! What a hart reads is not what the cache kept: it reads a half from its beginning, long
//! after the other hart left it. The last look over the memory behind the copy does the same
//! for the program: it takes the cache 200 times over, so what was copied back lies in the
//! PSRAM when it is compared and when an instruction is fetched from it.

#![expect(
    unsafe_code,
    reason = "the pass writes over the stack of every function that a compiler makes, so it is assembly, and an attribute cannot stand at its macro"
)]

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use oer_hil_services_hart_1::{Spoil, Whole, Wrong, Wrote};
use oer_portable_machine_riscv::{HartCycles, cycle64};
use oer_portable_values_counter::Ticks;
use oer_soc_espressif_family_platform_runtime::{layout::sections, placed_static};

/// What a hart leaves for the other and for its answer, and the registers it gives back.
#[repr(C)]
pub struct Part {
    /// The meetings it has come to.
    step: AtomicU32,
    errors: AtomicU32,
    /// Of the first: its address, what was read and what was due.
    at: AtomicU32,
    read: AtomicU32,
    due: AtomicU32,
    /// The octets of the program's place that were written and read.
    own: AtomicU32,
    saved: [AtomicU32; 14],
}

impl Part {
    const fn new() -> Self {
        Self {
            step: AtomicU32::new(0),
            errors: AtomicU32::new(0),
            at: AtomicU32::new(0),
            read: AtomicU32::new(0),
            due: AtomicU32::new(0),
            own: AtomicU32::new(0),
            saved: [const { AtomicU32::new(0) }; 14],
        }
    }
}

placed_static! {
    static PARTS: [Part; 2] = [Part::new(), Part::new()], in critical_data "hart_exchange";
}

const _: () = {
    if core::mem::size_of::<Part>() != 80
        || core::mem::offset_of!(Part, own) != 20
        || core::mem::offset_of!(Part, saved) != 24
    {
        panic!("the routine below knows a part's places");
    }
};

// `oer_whole_psram(hart, mix, free, end, begin, spoil)`: see the module. The pattern of a
// word is its address times an odd number, then changed in the bits of the mix, so no two words of the memory
// have one value.
//
// s0 this hart's part, s1 the other's, s2 the pattern's factor, s3 the mix, s4 the meetings,
// s5 and s6 this hart's half, s7 and s8 the other's, a0 the hart, a2 the memory behind the
// program, a3 its end, a4 the memory's begin, a5 the word that is spoilt.
core::arch::global_asm!(
    r#"
    .macro oer_meet
        addi s4, s4, 1
        fence rw, rw
        sw s4, 0(s0)
    1:  lw t1, 0(s1)
        bltu t1, s4, 1b
        fence rw, rw
    .endm

    # This hart's half of \lo..\hi and the other's.
    .macro oer_halves lo, hi
        sub t0, \hi, \lo
        srli t0, t0, 7
        slli t0, t0, 6
        add t0, t0, \lo
        mv s5, \lo
        mv s6, t0
        mv s7, t0
        mv s8, \hi
        beqz a0, 1f
        mv s5, t0
        mv s6, \hi
        mv s7, \lo
        mv s8, t0
    1:
    .endm

    # A word read as t2 where t1 was due, at t0.
    .macro oer_count
        lw t3, 4(s0)
        bnez t3, 7f
        sw t0, 8(s0)
        sw t2, 12(s0)
        sw t1, 16(s0)
    7:  addi t3, t3, 1
        sw t3, 4(s0)
    .endm

    .macro oer_fill
        mv t0, s5
    1:  mul t1, t0, s2
        xor t1, t1, s3
        sw t1, 0(t0)
        addi t0, t0, 4
        bltu t0, s6, 1b
    .endm

    .macro oer_look
        mv t0, s7
    1:  mul t1, t0, s2
        xor t1, t1, s3
        lw t2, 0(t0)
        beq t1, t2, 2f
        oer_count
    2:  addi t0, t0, 4
        bltu t0, s8, 1b
    .endm

    # Compare \from.. with \to.. for a4..a2's length; t0 runs in \from.
    .macro oer_same from, to
        mv t0, \from
        mv t4, \to
        sub t5, a2, a4
        add t5, t5, \from
    1:  lw t1, 0(t4)
        lw t2, 0(t0)
        beq t1, t2, 2f
        oer_count
    2:  addi t0, t0, 4
        addi t4, t4, 4
        bltu t0, t5, 1b
    .endm

    .macro oer_copy from, to
        mv t0, \from
        mv t4, \to
        sub t5, a2, a4
        add t5, t5, \from
    1:  lw t1, 0(t0)
        sw t1, 0(t4)
        addi t0, t0, 4
        addi t4, t4, 4
        bltu t0, t5, 1b
    .endm

    # Leave where a hart has counted.
    .macro oer_right
        lw t1, 4(s0)
        lw t2, 4(s1)
        or t1, t1, t2
        bnez t1, 9f
    .endm

    .pushsection .rwtext.oer_whole_psram, "ax", @progbits
    .balign 4
    .globl oer_whole_psram
    .type oer_whole_psram, @function
oer_whole_psram:
    la t0, {parts}
    addi t1, t0, 80
    beqz a0, 1f
    mv t2, t0
    mv t0, t1
    mv t1, t2
1:  sw s0, 24(t0)
    mv s0, t0
    sw s1, 28(s0)
    mv s1, t1
    sw s2, 32(s0)
    sw s3, 36(s0)
    sw s4, 40(s0)
    sw s5, 44(s0)
    sw s6, 48(s0)
    sw s7, 52(s0)
    sw s8, 56(s0)
    csrrci t0, mstatus, 8
    sw t0, 60(s0)
    csrrw t0, {tcontrol}, zero
    sw t0, 64(s0)
    li s2, 0x9e3779b1
    mv s3, a1
    lw s4, 0(s0)
    oer_meet

    # The memory behind the program.
    oer_halves a2, a3
    oer_fill
    oer_meet
    bnez a0, 1f
    beqz a5, 1f
    lw t1, 0(a5)
    xori t1, t1, 1
    sw t1, 0(a5)
1:  oer_meet
    oer_look
    oer_meet
    oer_right

    # The program, copied there; hart 0 copies and compares.
    bnez a0, 3f
    oer_copy a4, a2
    oer_same a2, a4
3:  oer_meet
    oer_right

    # Its own place.
    oer_halves a4, a2
    oer_fill
    oer_meet
    oer_look
    sub t0, s8, s7
    sw t0, 20(s0)
    oer_meet

    # The program back, whatever was counted.
    bnez a0, 3f
    oer_copy a2, a4
3:  oer_meet

    # What lies behind the copy still has its pattern.
    sub t5, a2, a4
    add t6, a2, t5
    oer_halves t6, a3
    oer_look
    oer_meet
    bnez a0, 3f
    oer_same a4, a2
3:  oer_meet
9:
    lw t0, 64(s0)
    csrw {tcontrol}, t0
    lw t0, 60(s0)
    andi t0, t0, 8
    lw s8, 56(s0)
    lw s7, 52(s0)
    lw s6, 48(s0)
    lw s5, 44(s0)
    lw s4, 40(s0)
    lw s3, 36(s0)
    lw s2, 32(s0)
    lw s1, 28(s0)
    lw s0, 24(s0)
    csrs mstatus, t0
    ret
    .size oer_whole_psram, . - oer_whole_psram
    .popsection
    # Its frame, as the compiler says each of its own functions': none.
    .pushsection .stack_sizes, "o", @progbits, .rwtext.oer_whole_psram
    .word oer_whole_psram
    .byte 0
    .popsection
    .purgem oer_meet
    .purgem oer_halves
    .purgem oer_count
    .purgem oer_fill
    .purgem oer_look
    .purgem oer_same
    .purgem oer_copy
    .purgem oer_right
    "#,
    parts = sym PARTS,
    tcontrol = const oer_portable_machine_riscv::trigger::TCONTROL,
);

// The block is sound: the routine is defined above by this name, for the ABI's registers.
unsafe extern "C" {
    fn oer_whole_psram(hart: u32, mix: u32, free: u32, end: u32, begin: u32, spoil: u32);
}

/// What both harts are asked of a pass, the same for each.
#[derive(Clone, Copy)]
pub struct Pass {
    mix: u32,
    spoil: Spoil,
}

/// The octets of a line of the data cache.
const LINE: usize = oer_soc_espressif_esp32s31_ip_cache_block::LINE_BYTES as usize;

/// Where the PSRAM begins, where the program ends in it and where it ends.
fn places() -> Option<(u32, u32, u32)> {
    let psram = oer_soc_espressif_esp32s31_platform_layout::LAYOUT.psram;
    let program = u32::try_from(sections().bss.end.checked_next_multiple_of(LINE)?).ok()?;
    let (begin, end) = (psram.origin(), psram.end());
    // The copy of the program fits behind it, and leaves the last look its memory.
    let copied = program.checked_sub(begin)?.checked_mul(4)?;
    (begin.checked_add(copied)? < end).then_some((begin, program, end))
}

/// Make the pass's part of `hart`; the other hart makes its own meanwhile.
fn pass_on(hart: u32, pass: Pass) {
    let Some((begin, program, end)) = places() else {
        return;
    };
    let spoilt = match pass.spoil {
        Spoil::Nothing => 0,
        // A word of hart 0's half, which hart 1 reads.
        Spoil::OneWord => program,
    };
    // SAFETY: the memory is the mapped PSRAM, whole and word-aligned. Nothing of the program
    // uses it meanwhile: both harts are inside the routine from its first meeting to its last,
    // with their interrupts masked, no device reads or writes the PSRAM in this image, and the
    // routine and all it uses lie in the SRAM. The program's own octets are as they were
    // before it returns; behind the program's end lies nothing of it.
    unsafe {
        oer_whole_psram(hart, pass.mix, program, end, begin, spoilt);
    }
}

pub fn asked(whole: Whole) -> Pass {
    for part in &PARTS {
        for word in [&part.errors, &part.at, &part.read, &part.due, &part.own] {
            // ORDERING: Relaxed: hart 1 is asked over an exchange after this.
            word.store(0, Relaxed);
        }
    }
    Pass {
        mix: whole.mix,
        spoil: whole.spoil,
    }
}

/// Hart 1's part.
pub fn beside(pass: Pass) {
    pass_on(1, pass);
}

/// Hart 0's part.
pub fn pass(pass: Pass) -> Ticks<HartCycles, u64> {
    let began = cycle64();
    pass_on(0, pass);
    cycle64().since(began)
}

/// What both found, once hart 1 has answered.
pub fn found(cycles: Ticks<HartCycles, u64>) -> Wrote {
    let (begin, program, end) = places().unwrap_or((0, 0, 0));
    // ORDERING: Relaxed: hart 1's answer over the exchange orders what it wrote.
    let [hart0, hart1] = [&PARTS[0], &PARTS[1]].map(|part| Wrong {
        words: part.errors.load(Relaxed),
        at: part.at.load(Relaxed),
        read: part.read.load(Relaxed),
        due: part.due.load(Relaxed),
    });
    // ORDERING: Relaxed: as above.
    let own = |part: &Part| part.own.load(Relaxed);
    Wrote {
        begin,
        program,
        end,
        own: own(&PARTS[0]).saturating_add(own(&PARTS[1])),
        hart0,
        hart1,
        cycles: cycles.count(),
    }
}
