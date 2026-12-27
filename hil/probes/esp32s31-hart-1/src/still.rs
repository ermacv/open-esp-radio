//! MEASURE (tasks/755): both harts' instruction caches and the data cache frozen, the PSRAM's pads
//! moved, a block read through the command port, and all of it put back; and what both harts read
//! of the PSRAM meanwhile. Not for merge.

#![expect(unsafe_code, reason = "a measuring branch")]

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use oer_hil_services_hart_1::{Checked, Do, STAGES, Stilled, TRAIL};
use oer_portable_machine_riscv::{cycle32, fence};
use oer_soc_espressif_family_platform_runtime::placed_static;

const WORDS: usize = 74;
placed_static! {
    static P: [AtomicU32; WORDS] = [const { AtomicU32::new(0) }; WORDS], in critical_data "hart_exchange";
}
const FLAGS: usize = 0;
const DIE: usize = 1;
const LOOK: usize = 2;
const HOME: usize = 13;
const DATA: usize = 24;
const STAMPS: usize = 56;
const AT_FREEZE: usize = 64;
const AXI: usize = 65;
const REST: usize = 66;
const FAILED: usize = 67;
const OUT: usize = 69;

const PREDICTOR_OFF: u32 = 1;
const LOOKS_AT: u32 = 2;

/// The eleven pads, the strobe's the ninth.
const PADS: usize = 0x2058_401c;
const STROBE: usize = 8;

core::arch::global_asm!(
    r#"
    # Every pad without a delay first, where asked. t0 the flags.
    .macro oer_none
        andi t1, t0, 16
        beqz t1, 99f
        li a5, 0x2058401c
        li t3, 11
        li t2, 0xffffff0f
    98:  lw t1, 0(a5)
        li t4, 3
        beq t3, t4, 97f
        and t1, t1, t2
        j 96f
    97:  li t4, 0xffc3f87f
        and t1, t1, t4
    96:  sw t1, 0(a5)
        addi a5, a5, 4
        addi t3, t3, -1
        bnez t3, 98b
        lw t1, -4(a5)
        fence iorw, iorw
    99:
    .endm
    # Behind the pads, where asked: a wait, a read for nothing.
    .macro oer_behind
        andi t1, t0, 4
        beqz t1, 99f
        csrr t2, mcycle
    98:  csrr t1, mcycle
        sub t1, t1, t2
        li t3, 1600
        bltu t1, t3, 98b
    99:  andi t1, t0, 8
        beqz t1, 99f
        li a6, 0x20503000
        lw t1, 4(a0)
        sw t1, 4(a6)
        li t1, 0x40000
        sw t1, 0(a6)
        li t3, 10000
    98:  lw t1, 0(a6)
        slli t1, t1, 13
        bgez t1, 99f
        addi t3, t3, -1
        bnez t3, 98b
    99:
    .endm

    .pushsection .rwtext.oer_still, "ax", @progbits
    .balign 4
    .globl oer_still
    .type oer_still, @function
    # a0 the words. No stack.
oer_still:
    csrrci t6, mstatus, 8
    csrr a1, 0x7c1
    lw t0, 0(a0)
    andi t1, t0, 1
    beqz t1, 1f
    li t2, 0x1030
    csrc 0x7c1, t2
1:  sw zero, 276(a0)
    li a2, 0x2c000000
    li t1, 0x13
    sw t1, 0x174(a2)
    csrr t1, mcycle
    sw t1, 224(a0)
    # Frozen, a miss waits.
    lw t1, 0x30(a2)
    li t2, 0xfffdffdd
    and t1, t1, t2
    li t2, 0x10011
    or t1, t1, t2
    sw t1, 0x30(a2)
    li t2, 0x40044
    li t3, 100000
2:  lw t1, 0x30(a2)
    and t4, t1, t2
    beq t4, t2, 3f
    addi t3, t3, -1
    bnez t3, 2b
    li t1, 1
    sw t1, 276(a0)
    j 8f
3:  csrr t1, mcycle
    sw t1, 228(a0)
    # The cache's controller at rest.
    li a3, 0x20502000
    lw t1, 0(a3)
    lw t2, 0x178(a3)
    sw t1, 256(a0)
    sw t2, 260(a0)
    li t3, 10000
4:  lw t1, 0(a3)
    lw t2, 0x178(a3)
    andi t1, t1, 0xff
    bnez t1, 5f
    bltz t2, 6f
5:  addi t3, t3, -1
    bnez t3, 4b
    li t1, 2
    sw t1, 276(a0)
    j 8f
6:  li t1, 10000
    sub t1, t1, t3
    sw t1, 264(a0)
    csrr t1, mcycle
    sw t1, 232(a0)
    andi t1, t0, 2
    beqz t1, 8f
    # The pads at the point looked at.
    oer_none
    addi a4, a0, 8
    li a5, 0x2058401c
    li t3, 11
1:  lw t1, 0(a4)
    sw t1, 0(a5)
    addi a4, a4, 4
    addi a5, a5, 4
    addi t3, t3, -1
    bnez t3, 1b
    lw t1, -4(a5)
    fence iorw, iorw
    oer_behind
    csrr t1, mcycle
    sw t1, 236(a0)
    # A block in two halves, through the port as the start's search left it.
    li a6, 0x20503000
    lw a7, 4(a0)
    addi a4, a0, 96
    li a3, 2
1:  sw a7, 4(a6)
    li t1, 0x40000
    sw t1, 0(a6)
    li t3, 10000
2:  lw t1, 0(a6)
    slli t1, t1, 13
    bgez t1, 3f
    addi t3, t3, -1
    bnez t3, 2b
    li t1, 3
    sw t1, 276(a0)
    j 7f
3:  addi t4, a6, 0x58
    li t3, 16
4:  lw t1, 0(t4)
    sw t1, 0(a4)
    addi t4, t4, 4
    addi a4, a4, 4
    addi t3, t3, -1
    bnez t3, 4b
    addi a7, a7, 64
    addi a3, a3, -1
    bnez a3, 1b
7:  csrr t1, mcycle
    sw t1, 240(a0)
    # The pads at the program's point.
    oer_none
    addi a4, a0, 52
    li a5, 0x2058401c
    li t3, 11
1:  lw t1, 0(a4)
    sw t1, 0(a5)
    addi a4, a4, 4
    addi a5, a5, 4
    addi t3, t3, -1
    bnez t3, 1b
    lw t1, -4(a5)
    fence iorw, iorw
    oer_behind
8:  csrr t1, mcycle
    sw t1, 244(a0)
    lw t1, 0x30(a2)
    li t2, 0xfffeffee
    and t1, t1, t2
    sw t1, 0x30(a2)
    li t2, 0x40044
1:  lw t1, 0x30(a2)
    and t1, t1, t2
    bnez t1, 1b
    csrr t1, mcycle
    sw t1, 248(a0)
    lw t1, 0x178(a2)
    sw t1, 268(a0)
    csrw 0x7c1, a1
    andi t6, t6, 8
    csrs mstatus, t6
    ret
    .size oer_still, . - oer_still
    .purgem oer_none
    .purgem oer_behind
    .popsection
    .pushsection .stack_sizes, "o", @progbits, .rwtext.oer_still
    .word oer_still
    .byte 0
    .popsection

    # 32 stretches of 32 lines of code each, a jump a line: twice an instruction cache.
    .pushsection .text.oer_chain, "ax", @progbits
    .balign 64
    .globl oer_chain
    .type oer_chain, @function
oer_chain:
    slli a0, a0, 11
    la t0, 5f
    add t0, t0, a0
    jr t0
    .balign 64
5:
    .rept 32
    .rept 31
    j 6f
    .balign 64
6:
    .endr
    ret
    .balign 64
    .endr
    .size oer_chain, . - oer_chain
    .popsection
    .pushsection .stack_sizes, "o", @progbits, .text.oer_chain
    .word oer_chain
    .byte 0
    .popsection
    "#
);

unsafe extern "C" {
    fn oer_still(words: *const AtomicU32);
    fn oer_chain(stretch: u32);
}

/// The word at `index` of the start's search, as the PSRAM's driver has it.
const fn data(index: u32) -> u32 {
    let mixed = index.wrapping_add(1).wrapping_mul(0x9e37_79b1);
    let mixed = (mixed ^ (mixed >> 15)).wrapping_mul(0x85eb_ca77);
    mixed ^ (mixed >> 13)
}

fn pads() -> [u32; 11] {
    // SAFETY: a measuring branch: the pads' words, read.
    core::array::from_fn(|pad| unsafe {
        core::ptr::with_exposed_provenance::<u32>(PADS + pad * 4).read_volatile()
    })
}

/// The point that the pads stand at.
fn stands(pads: &[u32; 11]) -> u32 {
    (15 + ((pads[0] >> 4) & 15)) - ((pads[STROBE] >> 7) & 15)
}

fn at(pads: &[u32; 11], point: u32, first: usize) {
    let (strobe, others) = (15_u32.saturating_sub(point), point.saturating_sub(15));
    for (pad, word) in pads.iter().enumerate() {
        let word = if pad == STROBE {
            word & !(0xf << 7 | 0xf << 18) | strobe << 7 | strobe << 18
        } else {
            word & !0xf0 | others << 4
        };
        P[first + pad].store(word, Relaxed);
    }
}

/// The memory a hart writes and reads: 128 KiB, a line at a time.
const LINES: usize = 2_048;
#[repr(C, align(64))]
struct Line([AtomicU32; 16]);
static MEMORY: [[Line; LINES]; 2] =
    [const { [const { Line([const { AtomicU32::new(0) }; 16]) }; LINES] }; 2];

pub struct Load {
    hart: usize,
    line: usize,
    round: u32,
    reads: bool,
    pass: u32,
    stretch: u32,
    checked: Checked,
}

impl Load {
    pub const fn new(hart: usize) -> Self {
        Self {
            hart,
            line: 0,
            round: 1,
            reads: false,
            pass: 0,
            stretch: 0,
            checked: Checked {
                rounds: 0,
                wrong: 0,
                at: 0,
                read: 0,
                due: 0,
                longest_line: 0,
                longest_code: 0,
            },
        }
    }

    /// The whole memory written, so that all that follows is read.
    fn fill(&mut self) {
        while !self.reads {
            self.step();
        }
        self.checked.longest_line = 0;
        self.checked.longest_code = 0;
    }

    fn step(&mut self) {
        let line = &MEMORY[self.hart][self.line].0;
        let began = cycle32();
        for (place, word) in line.iter().enumerate() {
            let at = core::ptr::from_ref(word).addr() as u32;
            let due = data(at ^ self.round.wrapping_mul(0x0100_0193));
            let _ = place;
            if self.reads {
                let read = word.load(Relaxed);
                if read != due {
                    if self.checked.wrong == 0 {
                        (self.checked.at, self.checked.read, self.checked.due) = (at, read, due);
                    }
                    self.checked.wrong += 1;
                }
            } else {
                word.store(due, Relaxed);
            }
        }
        fence();
        // Lines read and compared.
        self.checked.rounds += u32::from(self.reads);
        let took = cycle32().since(began).count();
        self.checked.longest_line = self.checked.longest_line.max(took);
        self.line += 1;
        if self.line == LINES {
            self.line = 0;
            // Written once, read seven times.
            self.pass = 1;
            self.reads = self.pass != 0;
            if self.pass == 0 {
                self.round = self.round.wrapping_add(1);
            }
        }
        if self.line % 16 == 0 {
            let began = cycle32();
            // SAFETY: the routine above, of 32 stretches.
            unsafe { oer_chain(self.stretch) };
            let took = cycle32().since(began).count();
            self.checked.longest_code = self.checked.longest_code.max(took);
            self.stretch = (self.stretch + 1) % 32;
        }
    }

    #[inline(never)]
    pub fn until(mut self, is_over: impl Fn() -> bool) -> Checked {
        self.fill();
        while !is_over() {
            self.step();
        }
        self.checked
    }
}

struct Looks {
    pads: [u32; 11],
    home: u32,
    block: u32,
    flags: u32,
    said: Stilled,
    load: Load,
}

impl Looks {
    /// One stillness, looking at `point` if there is one: whether the block was right.
    fn still(&mut self, point: Option<u32>) -> bool {
        // What both harts do between two of them.
        for _ in 0..1 + self.said.looks % 7 {
            self.load.step();
        }
        at(&self.pads, self.home, HOME);
        at(&self.pads, point.unwrap_or(self.home), LOOK);
        // The two words that the start's probe writes lie in block 2.
        self.block = if self.block >= 59 { 4 } else { self.block + 1 };
        P[DIE].store(self.block * 128, Relaxed);
        let looks = if point.is_some() { LOOKS_AT } else { 0 };
        P[FLAGS].store(self.flags | looks, Relaxed);
        for word in &P[DATA..DATA + 32] {
            word.store(0, Relaxed);
        }
        // SAFETY: a measuring branch: the routine above, with its words in the SRAM.
        unsafe { oer_still(P.as_ptr()) };
        let said = &mut self.said;
        said.looks += 1;
        let stamp = |stage: usize| P[STAMPS + stage].load(Relaxed);
        // Frozen, at rest, the pads, the block, the pads back, thawed; and the whole.
        let steps = if looks == 0 {
            [(0, 1), (1, 2), (2, 2), (2, 2), (2, 5), (5, 6), (0, 6)]
        } else {
            [(0, 1), (1, 2), (2, 3), (3, 4), (4, 5), (5, 6), (0, 6)]
        };
        for (longest, (from, to)) in said.longest.iter_mut().zip(steps) {
            *longest = (*longest).max(stamp(to).wrapping_sub(stamp(from)));
        }
        said.cycles += stamp(6).wrapping_sub(stamp(0));
        let status = P[AT_FREEZE].load(Relaxed) & 0xff;
        let moving = status != 0 || P[AXI].load(Relaxed) >> 31 == 0;
        said.moving += u32::from(moving);
        said.states |= status;
        said.rest_polls = said.rest_polls.max(P[REST].load(Relaxed));
        said.failed |= P[FAILED].load(Relaxed);
        let out = P[OUT].load(Relaxed);
        said.ran_out |= 1 << out & !1;
        if point.is_none() || out != 0 {
            return true;
        }
        let (mut bits, mut late) = (0, 0);
        for (index, word) in P[DATA..DATA + 32].iter().enumerate() {
            let wrong = word.load(Relaxed) ^ data(self.block * 32 + index as u32);
            bits |= wrong;
            if index >= 16 {
                late |= wrong;
            }
        }
        said.wrong_bits |= bits;
        said.wrong += u32::from(bits != 0);
        // Wrong in the second transaction.
        said.stays += u32::from(late != 0);
        if bits != 0 && said.moves == 0 {
            // When it began and ended, how often it came back, in which blocks, and the first.
            let [span, runs, first, blocks, place, second] = &mut said.trail;
            if span[1] + 1 != said.looks {
                runs[0] += 1;
            }
            if span[0] == 0 {
                span[0] = said.looks;
                runs[1] = self.block;
                let mut kept = 0;
                for (index, word) in P[DATA..DATA + 32].iter().enumerate() {
                    let (read, due) = (word.load(Relaxed), data(self.block * 32 + index as u32));
                    if read != due {
                        if kept == 0 {
                            *first = [read, due];
                            place[0] = index as u32;
                        } else if kept == 1 {
                            *second = [read, due];
                        }
                        kept += 1;
                    }
                }
                place[1] = kept;
            }
            span[1] = said.looks;
            blocks[usize::from(self.block >= 32)] |= 1 << (self.block % 32);
        }
        bits == 0
    }

    /// Whether eight blocks read right there.
    fn right(&mut self, point: u32) -> bool {
        (0..8).all(|_| self.still(Some(point)))
    }

    fn moves(&mut self, to: u32) {
        self.home = to;
        self.still(Some(to));
        let said = &mut self.said;
        if let Some(place) = said.trail.get_mut(said.moves as usize) {
            *place = [said.looks, to];
        }
        said.moves += 1;
    }

    fn follow(&mut self) {
        const D: u32 = 5;
        let (below, above) = (self.home - D, self.home + D);
        match (self.still(Some(below)), self.still(Some(above))) {
            (true, true) => {}
            (false, true) => {
                if self.right(above + 1) {
                    self.moves(self.home + 1);
                } else {
                    self.said.stays += 1;
                }
            }
            (true, false) => {
                if self.right(below - 1) {
                    self.moves(self.home - 1);
                } else {
                    self.said.stays += 1;
                }
            }
            (false, false) => self.said.stays += 1,
        }
    }
}

/// Hart 0's part: `looks` of them.
#[inline(never)]
pub fn run(what: Do, (predictor, way): (bool, u32), looks: u32, code: u8) -> Stilled {
    let pads = pads();
    let home = stands(&pads);
    let mut run = Looks {
        pads,
        home,
        block: 3,
        flags: way | if predictor { 0 } else { PREDICTOR_OFF },
        said: Stilled {
            code,
            home,
            looks: 0,
            wrong: 0,
            wrong_bits: 0,
            longest: [0; STAGES],
            cycles: 0,
            moving: 0,
            states: 0,
            rest_polls: 0,
            failed: 0,
            ran_out: 0,
            moves: 0,
            stays: 0,
            trail: [[0; 2]; TRAIL],
            hart0: Load::new(0).checked,
            hart1: None,
        },
        load: Load::new(0),
    };
    run.load.fill();
    match what {
        Do::Nothing => {
            for _ in 0..looks {
                run.still(None);
            }
        }
        Do::Look { point } => {
            for _ in 0..looks {
                run.still(Some(point.into()));
            }
        }
        Do::From { home: from, point } => {
            run.home = from.into();
            run.still(Some(from.into()));
            for _ in 0..looks {
                run.still(Some(point.into()));
            }
            run.home = home;
            run.still(Some(home));
        }
        Do::Follow { from } => {
            run.moves(from.into());
            while run.said.looks < looks {
                run.follow();
            }
            run.home = home;
            run.still(Some(home));
        }
    }
    let mut said = run.said;
    said.hart0 = run.load.checked;
    said
}
