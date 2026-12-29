//! The doors by which one hart enters the other: its software interrupt (`msip`), the pending
//! byte of a line in its interrupt controller, and a `FROM_CPU` word of the chip.
//!
//! Each hart has five lines of the probe's own ([`Bell`], [`Beside`], [`Below`]), bound at the
//! start and closed but in a run. What the harts say to each other in a run lies in
//! [`Side`], in the SRAM. One of them stands as asked and the other rings, both on their
//! threads, which they keep for the run. Every wait has a bound.

use core::{
    marker::PhantomData,
    sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed, Ordering::SeqCst},
};

use oer_hil_services_hart_1::{
    Door, Half, LONG, Ring, RingBoth, Rung, Span, State, WAITED, Windowed,
};
use oer_portable_machine_mmio::{
    At, Block, InterruptSource, Registers, SourceNumber, assume_owned, sharing,
};
use oer_portable_machine_riscv::{
    OnHart, cycle32, fence_o_rw, fence_w_o, interrupt_free, wait_for_interrupt,
};
use oer_portable_values_bounded::Index;
use oer_soc_espressif_esp32s31_pac::{
    Interrupt,
    clic::{
        Clic, ClicDivision, ClicEnables, ClicEnablesWords, ClicObserver, ClicPending,
        ClicPendingWords, attr, clic_divide, ip,
    },
    clint::{msip, mtime_lo},
    hp_system::{FromCpu2, FromCpu2Words, FromCpu3, FromCpu3Words},
    instances,
};
use oer_soc_espressif_family_interrupt_table::Leaves;
use oer_soc_espressif_family_platform_runtime::placed_static;

type Line = Index<{ ip::COUNT }>;

/// The lines, on each hart.
const MSIP: Line = Index::constant::<3>();
const BELOW: Line = Index::constant::<16>();
const PENDED: Line = Index::constant::<17>();
const BESIDE: Line = Index::constant::<18>();
const FROM_CPU: Line = Index::constant::<19>();
/// Those that a store of the pending byte alone enters.
const EDGES: [Line; 3] = [BELOW, PENDED, BESIDE];
const OWN: [Line; 5] = [MSIP, BELOW, PENDED, BESIDE, FROM_CPU];
/// The program's other lines, which pend by themselves.
const LIVE: core::ops::RangeInclusive<usize> = 40..=42;

/// The cycles of a microsecond.
const MICRO: u32 = 320;
/// A ring that is not taken so long after is lost.
const LOST: u32 = 1_000 * MICRO;
/// How long one hart waits for the other's next step.
const STEP: u32 = 20_000 * MICRO;
/// How long nothing may come where nothing should.
const QUIET: u32 = 20 * MICRO;

/// What a hart says and is told while it is rung.
struct Side {
    /// What the giver wrote before it rang last, and what the handler found.
    number: AtomicU32,
    taken: AtomicU32,
    /// The timer's count at the handler's first instruction, and the entries.
    at: AtomicU32,
    entries: AtomicU32,
    beside: AtomicU32,
    /// The number whose handler stays inside, that it does, and that it may go.
    stays: AtomicU32,
    inside: AtomicU32,
    go: AtomicU32,
    /// The round that the hart stands ready for, the one that was rung, and the one that is over.
    ready: AtomicU32,
    rang: AtomicU32,
    over: AtomicU32,
    /// The count as it opened its interrupts.
    opened: AtomicU32,
    /// What went otherwise on this hart.
    early: AtomicU32,
    unseen: AtomicU32,
}

impl Side {
    const fn new() -> Self {
        Self {
            number: AtomicU32::new(0),
            taken: AtomicU32::new(0),
            at: AtomicU32::new(0),
            entries: AtomicU32::new(0),
            beside: AtomicU32::new(0),
            stays: AtomicU32::new(0),
            inside: AtomicU32::new(0),
            go: AtomicU32::new(0),
            ready: AtomicU32::new(0),
            rang: AtomicU32::new(0),
            over: AtomicU32::new(0),
            opened: AtomicU32::new(0),
            early: AtomicU32::new(0),
            unseen: AtomicU32::new(0),
        }
    }

    fn begin(&self) {
        for word in [
            &self.number,
            &self.taken,
            &self.at,
            &self.entries,
            &self.beside,
            &self.stays,
            &self.inside,
            &self.go,
            &self.ready,
            &self.rang,
            &self.over,
            &self.opened,
            &self.early,
            &self.unseen,
        ] {
            word.store(0, SeqCst);
        }
    }
}

/// The words that the harts meet by outside a run of rings, and a hart's view of its lines.
struct Meeting {
    turn: AtomicU32,
    count: AtomicU32,
    msip: AtomicU32,
    lines: [AtomicU32; ip::COUNT],
}

placed_static! {
    static SIDE0: Side = Side::new(), in critical_data "hart_exchange";
    static SIDE1: Side = Side::new(), in critical_data "hart_exchange";
    static MEETING: Meeting = Meeting {
        turn: AtomicU32::new(0),
        count: AtomicU32::new(0),
        msip: AtomicU32::new(0),
        lines: [const { AtomicU32::new(0) }; ip::COUNT],
    }, in critical_data "hart_exchange";
}

placed_static! {
    /// Whether the handlers of the hart that crashes nest: the lower rings the upper, which traps.
    static NESTS: AtomicBool = AtomicBool::new(false), in critical_data "hart_exchange";
}

#[expect(unsafe_code, reason = "a measure, not merged")]
unsafe extern "C" {
    static __runtime_stack_hart0_bottom: u8;
    static __runtime_stack_hart1_bottom: u8;
    static __runtime_isr_stack_hart0_guard_end: u8;
    static __runtime_isr_stack_hart1_guard_end: u8;
}

placed_static! {
    /// 0: none; 1: below the task's stack; 2: below the interrupts'.
    static WALKS: AtomicU32 = AtomicU32::new(0), in critical_data "hart_exchange";
}

pub fn store_below(interrupt: bool) {
    WALKS.store(if interrupt { 2 } else { 1 }, SeqCst);
}

#[expect(unsafe_code, reason = "a measure, not merged")]
fn walk<const H: u8>(interrupt: bool) {
    let bottom = match (H, interrupt) {
        (0, false) => (&raw const __runtime_stack_hart0_bottom).addr(),
        (_, false) => (&raw const __runtime_stack_hart1_bottom).addr(),
        (0, true) => (&raw const __runtime_isr_stack_hart0_guard_end).addr(),
        (_, true) => (&raw const __runtime_isr_stack_hart1_guard_end).addr(),
    };
    for word in 0..200_usize {
        let at: *mut u32 = core::ptr::with_exposed_provenance_mut(bottom - 4 * word);
        // SAFETY: a measure: the lowest word of the stack is written with what it holds, and the
        // words of the guard below it belong to nobody.
        unsafe { at.write_volatile(at.read_volatile()) }
    }
}

/// Trap on hart `H` in the handler of its `msip`, entered from the handler of the line below. An
/// upper handler that does not come leaves the hart here, and the watchdog ends the program.
pub fn trap_nested<const H: u8>(on: &OnHart<H>) -> ! {
    if WALKS.load(SeqCst) == 1 {
        walk::<H>(false);
    }
    NESTS.store(true, SeqCst);
    let mut lines = Lines::claim(on);
    lines.open(on);
    lines.pends.pend_line(BELOW, on);
    loop {
        wait_for_interrupt();
    }
}

/// Let a hart that said that it is ready come to its wait.
pub fn settle() {
    until(LOST, || false);
}

/// Whether the handlers nest: a call that comes back, so that its caller keeps its own way back
/// on the stack, as a function does that faults in the middle of its work.
#[inline(never)]
fn nests() -> bool {
    NESTS.load(SeqCst)
}

/// The upper handler's end.
#[inline(never)]
fn trap_in_the_upper() {
    if nests() {
        oer_portable_machine_riscv::illegal_instruction()
    }
}

/// The lower handler's: the upper comes at the store or a few instructions behind it.
#[inline(never)]
fn ring_from_the_lower(words: &Words) -> bool {
    words
        .own_bell
        .write_shared::<{ msip::OFFSET }>(msip::MSIP_MASK);
    until(STEP, || false)
}

/// What hart `H` is rung by.
#[inline(always)]
const fn side<const H: u8>() -> &'static Side {
    if H == 0 { &SIDE0 } else { &SIDE1 }
}

/// The words of a core-local block that a run needs.
struct BellWords;

impl Registers for BellWords {
    type Sharing = sharing::Shared;
    const WORDS: &'static [usize] = &[msip::OFFSET, mtime_lo::OFFSET];
}

type Bells<P> = Block<At<P>, BellWords>;

/// Every word of the three doors as hart `H` reaches them.
struct Words {
    own_bell: Bells<instances::Clint>,
    other_bell: Bells<instances::ClintOther>,
    from_cpu2: FromCpu2,
    from_cpu3: FromCpu3,
}

impl Words {
    fn claim() -> Self {
        #[expect(
            unsafe_code,
            clippy::disallowed_methods,
            reason = "the probe's claim of the core-local blocks, which nobody owns, and its second one of two software interrupts"
        )]
        // SAFETY: the core-local blocks have no owner in the model. The two `FROM_CPU` words are
        // the root's, whose lines the probe alone takes, so the letter of `assume_owned`'s
        // contract is not kept for them: they are stored whole, by volatile accesses at fixed
        // addresses with no reference to memory.
        let (own_bell, other_bell, two, three) = unsafe {
            assume_owned::<(
                Bells<instances::Clint>,
                Bells<instances::ClintOther>,
                Block<At<instances::HpSys>, FromCpu2Words>,
                Block<At<instances::HpSys>, FromCpu3Words>,
            )>()
        };
        Self {
            own_bell,
            other_bell,
            from_cpu2: FromCpu2::new(two),
            from_cpu3: FromCpu3::new(three),
        }
    }

    /// The timer's count, which runs by the CPU's clock.
    #[inline(always)]
    fn now(&self) -> u32 {
        self.own_bell.read::<{ mtime_lo::OFFSET }>()
    }
}

/// A door, as its handler lowers it.
pub trait Lowered: 'static {
    /// Take the request of hart `H` down.
    fn lower<const H: u8>(words: &Words_);
}

/// The handler's words: a name for the trait alone.
pub struct Words_(Words);

/// By `msip`.
pub struct ByMsip;
/// By the pending byte, which the entry itself cleared.
pub struct ByPend;
/// By the `FROM_CPU` word whose source is routed to the hart.
pub struct ByFromCpu;

impl Lowered for ByMsip {
    #[inline(always)]
    fn lower<const H: u8>(words: &Words_) {
        words.0.own_bell.write_shared::<{ msip::OFFSET }>(0);
    }
}

impl Lowered for ByPend {
    #[inline(always)]
    fn lower<const H: u8>(_: &Words_) {}
}

impl Lowered for ByFromCpu {
    #[inline(always)]
    fn lower<const H: u8>(words: &Words_) {
        if H == 0 {
            words.0.from_cpu3.store_clear_hp_cpu_int_from_cpu_3();
        } else {
            words.0.from_cpu2.store_clear_hp_cpu_int_from_cpu_2();
        }
    }
}

/// The part of hart `H`'s row of a door.
pub struct Bell<const H: u8, D>(Words_, PhantomData<fn() -> D>);
/// The part of its row of the line that it pends itself, above the doors.
pub struct Beside<const H: u8>(());
/// The part of its row of the line below the doors, whose handler stays until its round is over.
pub struct Below<const H: u8>(Words_);

impl<const H: u8, D> Bell<H, D> {
    pub fn new() -> Self {
        Self(Words_(Words::claim()), PhantomData)
    }
}

impl<const H: u8> Beside<H> {
    pub const fn new() -> Self {
        Self(())
    }
}

impl<const H: u8> Below<H> {
    pub fn new() -> Self {
        Self(Words_(Words::claim()))
    }
}

/// The sources that the rows name. But for the two of `FROM_CPU` they are of blocks that no code
/// of ours switches on: a row has a source, and nothing raises these.
macro_rules! sources {
    ($($part:ty = $source:ident;)*) => {$(
        impl InterruptSource for $part {
            const SOURCE: SourceNumber = Interrupt::$source.source();
        }
    )*};
}
sources! {
    Bell<0, ByMsip> = JPEG;
    Bell<1, ByMsip> = PPA;
    Bell<0, ByPend> = DMA2D_IN_CH0;
    Bell<1, ByPend> = DMA2D_IN_CH1;
    Bell<0, ByFromCpu> = CPU_INTR_FROM_CPU_3;
    Bell<1, ByFromCpu> = CPU_INTR_FROM_CPU_2;
    Beside<0> = DMA2D_IN_CH2;
    Beside<1> = DMA2D_OUT_CH0;
    Below<0> = DMA2D_OUT_CH1;
    Below<1> = DMA2D_OUT_CH2;
}

impl<const H: u8, D: Lowered> Bell<H, D> {
    /// The door's one handler: the time, the request down, then the number.
    #[inline(always)]
    pub fn enter(&mut self) -> Leaves {
        let at = self.0.0.now();
        D::lower::<H>(&self.0);
        fence_o_rw();
        if NESTS.load(SeqCst) {
            if WALKS.load(SeqCst) == 2 {
                walk::<H>(true);
            }
            trap_in_the_upper();
        }
        let side = side::<H>();
        let number = side.number.load(SeqCst);
        // ORDERING: Relaxed: the other hart reads it once it has read `taken`, whose store below is
        // `SeqCst` and follows it.
        side.at.store(at, Relaxed);
        side.entries.fetch_add(1, SeqCst);
        side.taken.store(number, SeqCst);
        if number != 0 && side.stays.load(SeqCst) == number {
            side.inside.store(number, SeqCst);
            until(STEP, || side.go.load(SeqCst) == number);
        }
        Leaves::Over
    }
}

impl<const H: u8> Beside<H> {
    #[inline(always)]
    pub fn enter(&mut self) -> Leaves {
        side::<H>().beside.fetch_add(1, SeqCst);
        Leaves::Over
    }
}

impl<const H: u8> Below<H> {
    #[inline(always)]
    pub fn enter(&mut self) -> Leaves {
        if NESTS.load(SeqCst) && ring_from_the_lower(&self.0.0) {
            return Leaves::Over;
        }
        let side = side::<H>();
        let round = side.ready.load(SeqCst).wrapping_add(1);
        side.ready.store(round, SeqCst);
        until(STEP, || side.over.load(SeqCst) == round);
        Leaves::Over
    }
}

/// Look until `done`, for `cycles` at the longest: whether it was.
#[inline(always)]
fn until(cycles: u32, mut done: impl FnMut() -> bool) -> bool {
    let from = cycle32();
    loop {
        if done() {
            return true;
        }
        if cycle32().since(from).count() > cycles {
            return done();
        }
    }
}

/// The controller of hart `H` as that hart reaches it, and the other hart's through its window.
struct Lines<const H: u8> {
    set: Clic,
    seen: ClicObserver,
    enables: ClicEnables<H>,
    pends: ClicPending<H>,
    other_seen: ClicObserver<At<instances::ClicOther>>,
    other_pends: ClicPending<H, At<instances::ClicOther>>,
    words: Words,
}

type Division<P> = Block<At<P>, ClicDivision>;

impl<const H: u8> Lines<H> {
    /// Made on hart `H`, whose controller the addresses reach.
    fn claim(_: &OnHart<H>) -> Self {
        #[expect(
            unsafe_code,
            clippy::disallowed_methods,
            reason = "the probe's second claim of its hart's lines, and the one of the other hart's window, which nobody owns"
        )]
        // SAFETY: the hart's own words are the root's; the letter of `assume_owned`'s contract is
        // not kept. The claim stores the trigger, the enable and the pending bytes of the five
        // lines whose rows are the probe's and whose switches it dropped, and reads the others.
        // Through the window it stores the pending byte of one of those lines of the other
        // hart. The blocks are volatile accesses at fixed addresses with no reference to memory.
        let (own, enables, pends, (other, other_pends)) = unsafe {
            assume_owned::<(
                Division<instances::Clic>,
                Block<At<instances::Clic>, ClicEnablesWords>,
                Block<At<instances::Clic>, ClicPendingWords>,
                (
                    Division<instances::ClicOther>,
                    Block<At<instances::ClicOther>, ClicPendingWords>,
                ),
            )>()
        };
        let (set, seen) = clic_divide(own);
        Self {
            set,
            seen,
            enables: ClicEnables::new(enables),
            pends: ClicPending::new(pends),
            other_seen: clic_divide(other).1,
            other_pends: ClicPending::new(other_pends),
            words: Words::claim(),
        }
    }

    /// Open the five lines, each with nothing pending.
    fn open(&mut self, on: &OnHart<H>) {
        self.lower_all();
        for line in EDGES {
            self.set.modify_attr(line, |attributes| {
                attributes.set_trig(attr::Trig::PositiveEdge);
            });
            self.pends.clear_line(line, on);
        }
        for line in OWN {
            self.enables.enable_line(line, on);
        }
    }

    fn close(&mut self, on: &OnHart<H>) {
        for line in OWN {
            self.enables.disable_line(line, on);
        }
        self.lower_all();
        // Closed as the hart's start wired them: a run after this one is as the first.
        for line in EDGES {
            self.set.modify_attr(line, |attributes| {
                attributes.set_trig(attr::Trig::PositiveLevel);
            });
            self.pends.clear_line(line, on);
        }
    }

    /// The hart's own requests down.
    fn lower_all(&self) {
        self.words.own_bell.write_shared::<{ msip::OFFSET }>(0);
        if H == 0 {
            self.words.from_cpu3.store_clear_hp_cpu_int_from_cpu_3();
        } else {
            self.words.from_cpu2.store_clear_hp_cpu_int_from_cpu_2();
        }
        fence_o_rw();
    }

    /// Ring the other hart by `door`: one store.
    #[inline(always)]
    fn ring(&self, door: Door, on: &OnHart<H>) {
        match door {
            Door::Msip => self
                .words
                .other_bell
                .write_shared::<{ msip::OFFSET }>(msip::MSIP_MASK),
            Door::Pend => self.other_pends.pend_line(PENDED, on),
            Door::FromCpu if H == 0 => self.words.from_cpu2.store_set_hp_cpu_int_from_cpu_2(),
            Door::FromCpu => self.words.from_cpu3.store_set_hp_cpu_int_from_cpu_3(),
        }
    }

    /// Read the word of `door` back.
    #[inline(always)]
    fn read_back(&self, door: Door) -> bool {
        match door {
            Door::Msip => self.words.other_bell.read::<{ msip::OFFSET }>() != 0,
            Door::Pend => self.other_seen.read_ip(PENDED).ip(),
            Door::FromCpu if H == 0 => self
                .words
                .from_cpu2
                .read_hp_cpu_int_from_cpu_2()
                .hp_cpu_int_from_cpu_2(),
            Door::FromCpu => self
                .words
                .from_cpu3
                .read_hp_cpu_int_from_cpu_3()
                .hp_cpu_int_from_cpu_3(),
        }
    }

    /// Both harts' lines as they stand: hart `H`'s own, then the other's.
    fn stand(&self) -> [[u32; ip::COUNT]; 2] {
        [
            core::array::from_fn(|line| Index::new(line).map_or(0, |line| word(&self.seen, line))),
            core::array::from_fn(|line| {
                Index::new(line).map_or(0, |line| word(&self.other_seen, line))
            }),
        ]
    }
}

/// The four bytes of a line.
fn word<P: oer_portable_machine_mmio::Placement>(seen: &ClicObserver<P>, line: Line) -> u32 {
    let attributes = seen.read_attr(line);
    u32::from(seen.read_ip(line).ip())
        | u32::from(seen.read_ie(line).ie()) << 8
        | (attributes.shv().register_bits() | attributes.trig().register_bits()) << 16
        | attributes.mode().get() << 22
        | u32::from(seen.read_ctl(line).ctl()) << 24
}

/// How many lines of both harts differ, but for the pending bit of those that live.
fn differing(before: &[[u32; ip::COUNT]; 2], after: &[[u32; ip::COUNT]; 2]) -> u32 {
    let mut differing = 0_u32;
    for (before, after) in before.iter().zip(after) {
        for ((was, is), line) in before.iter().zip(after).zip(0_usize..) {
            let of = if LIVE.contains(&line) { !1 } else { u32::MAX };
            if was & of != is & of {
                differing = differing.saturating_add(1);
            }
        }
    }
    differing
}

/// The least, the most and all of a time.
struct Times {
    least: u32,
    most: u32,
    all: u64,
    of: u32,
}

impl Times {
    const fn new() -> Self {
        Self {
            least: u32::MAX,
            most: 0,
            all: 0,
            of: 0,
        }
    }

    fn add(&mut self, cycles: u32) {
        self.least = self.least.min(cycles);
        self.most = self.most.max(cycles);
        self.all = self.all.wrapping_add(u64::from(cycles));
        self.of = self.of.wrapping_add(1);
    }

    fn span(&self) -> Span {
        Span {
            least: if self.of == 0 { 0 } else { self.least },
            mean: self
                .all
                .checked_div(u64::from(self.of))
                .and_then(|mean| u32::try_from(mean).ok())
                .unwrap_or(0),
            most: self.most,
        }
    }
}

/// Before a run of rings of hart `T` is asked of the other hart.
pub fn begin(asked: &Ring) {
    of(asked.target).begin();
}

pub fn begin_both() {
    SIDE0.begin();
    SIDE1.begin();
}

fn of(hart: oer_hil_services_hart_1::Which) -> &'static Side {
    match hart {
        oer_hil_services_hart_1::Which::Hart0 => &SIDE0,
        oer_hil_services_hart_1::Which::Hart1 => &SIDE1,
    }
}

/// The round that ends a run.
const END: u32 = u32::MAX;

/// Stand as `asked` on hart `H` and be rung: whether every step came.
pub fn stand<const H: u8>(asked: Ring, on: &OnHart<H>) -> bool {
    let mut lines = Lines::claim(on);
    let side = side::<H>();
    lines.open(on);
    let mut came = true;
    for round in 1..=asked.rounds {
        came = stand_once(&lines, asked, round, on);
        if !came {
            break;
        }
    }
    until(STEP, || side.over.load(SeqCst) == END);
    lines.close(on);
    came
}

fn stand_once<const H: u8>(lines: &Lines<H>, asked: Ring, round: u32, on: &OnHart<H>) -> bool {
    let side = side::<H>();
    let is_over = || side.over.load(SeqCst) == round;
    match asked.state {
        State::Rests => {
            let from = cycle32();
            side.ready.store(round, SeqCst);
            // As an executor does: it looks and waits masked, and the entry comes as it opens.
            while !is_over() {
                interrupt_free(|| {
                    if side.taken.load(SeqCst) != round && !is_over() {
                        wait_for_interrupt();
                    }
                });
                if cycle32().since(from).count() > STEP {
                    return false;
                }
            }
            true
        }
        // Rung from its own handler too, it computes when the first ring comes.
        State::Computes | State::Inside => {
            side.ready.store(round, SeqCst);
            until(STEP, is_over)
        }
        State::Below => {
            // The handler says that it stands ready, and stays until the round is over.
            lines.pends.pend_line(BELOW, on);
            until(STEP, is_over)
        }
        State::Masked => {
            let rang = interrupt_free(|| {
                side.ready.store(round, SeqCst);
                let rang = until(STEP, || side.rang.load(SeqCst) == round);
                if until(QUIET, || side.taken.load(SeqCst) == round) {
                    side.early.fetch_add(1, SeqCst);
                }
                let line = match asked.door {
                    Door::Msip => MSIP,
                    Door::Pend => PENDED,
                    Door::FromCpu => FROM_CPU,
                };
                if !lines.seen.read_ip(line).ip() {
                    side.unseen.fetch_add(1, SeqCst);
                }
                side.opened.store(lines.words.now(), SeqCst);
                rang
            });
            rang && until(STEP, is_over)
        }
    }
}

/// Ring the other hart, hart `T`, as `asked`, from hart `H`.
pub fn give<const H: u8, const T: u8>(asked: Ring, on: &OnHart<H>) -> Rung {
    let lines = Lines::claim(on);
    let side = side::<T>();
    let mut rung = Rung {
        rings: 0,
        entries: 0,
        silent: 0,
        early: 0,
        unseen: 0,
        differing: 0,
        stopped: false,
        store: Span::NONE,
        read: Span::NONE,
        entered: Span::NONE,
    };
    let (mut stores, mut reads, mut entered) = (Times::new(), Times::new(), Times::new());
    let mut before = None;
    for round in 1..=asked.rounds {
        if !until(STEP, || side.ready.load(SeqCst) == round) {
            rung.stopped = true;
            break;
        }
        let before = before.get_or_insert_with(|| lines.stand());
        // The hart is in its state by then, asleep if it sleeps.
        until(MICRO.wrapping_mul(2), || false);
        let twice = matches!(asked.state, State::Inside);
        let number = if twice {
            round.wrapping_mul(2).wrapping_sub(1)
        } else {
            round
        };
        if twice {
            side.stays.store(number, SeqCst);
        }
        side.number.store(number, SeqCst);
        fence_w_o();
        let from = lines.words.now();
        let cycles = cycle32();
        lines.ring(asked.door, on);
        let stored = cycle32();
        let _ = lines.read_back(asked.door);
        let read = cycle32();
        rung.rings = rung.rings.saturating_add(1);
        stores.add(stored.since(cycles).count());
        reads.add(read.since(stored).count());
        side.rang.store(round, SeqCst);
        let mut last = number;
        let mut since = from;
        if twice {
            until(LOST, || side.inside.load(SeqCst) == number);
            last = number.wrapping_add(1);
            side.number.store(last, SeqCst);
            fence_w_o();
            lines.ring(asked.door, on);
            rung.rings = rung.rings.saturating_add(1);
            if until(QUIET, || side.taken.load(SeqCst) == last) {
                rung.early = rung.early.saturating_add(1);
            }
            since = lines.words.now();
            side.go.store(number, SeqCst);
        }
        // A masked hart opens long after the ring.
        if until(LOST, || side.taken.load(SeqCst) == last) {
            if matches!(asked.state, State::Masked) {
                since = side.opened.load(SeqCst);
            }
            entered.add(side.at.load(SeqCst).wrapping_sub(since));
        } else {
            rung.silent = rung.silent.saturating_add(1);
            // A hart that sleeps is woken by the door that is known.
            lines.ring(Door::FromCpu, on);
        }
        if round == asked.rounds {
            // A second entry has its time, and then the lines are looked at.
            until(QUIET, || false);
            rung.differing = differing(before, &lines.stand());
        }
        side.over.store(round, SeqCst);
    }
    rung.entries = side.entries.load(SeqCst);
    rung.early = rung.early.saturating_add(side.early.load(SeqCst));
    rung.unseen = side.unseen.load(SeqCst);
    until(MICRO.wrapping_mul(100), || false);
    side.over.store(END, SeqCst);
    rung.store = stores.span();
    rung.read = reads.span();
    rung.entered = entered.span();
    rung
}

/// Ring the other hart and be rung by it, both at once.
pub fn both<const H: u8, const T: u8>(asked: RingBoth, on: &OnHart<H>) -> Half {
    let mut lines = Lines::claim(on);
    lines.open(on);
    let (mine, other) = (side::<H>(), side::<T>());
    mine.ready.store(1, SeqCst);
    let mut half = Half {
        rings: 0,
        lost: 0,
        found: 0,
        pends: 0,
        beside: 0,
        differing: 0,
        entries: 0,
        slowest: 0,
        waits: [0; 8],
        own_waits: [0; 8],
        long: 0,
        pending: 0,
        moved: 0,
    };
    // Both have their lines open before either looks at them.
    until(STEP, || other.ready.load(SeqCst) == 1);
    let before = lines.stand();
    let mut draws = asked.seed.wrapping_add(u32::from(H)) | 1;
    for _ in 0..asked.rounds {
        // A xorshift of 32 bits, as the waiters'.
        draws ^= draws << 13;
        draws ^= draws >> 17;
        draws ^= draws << 5;
        for _ in 0..=(draws & 1) {
            half.rings = half.rings.saturating_add(1);
            other.number.store(half.rings, SeqCst);
            fence_w_o();
            lines.ring(asked.door, on);
            until((draws >> 8) & 0x1ff, || false);
        }
        half.pends = half.pends.saturating_add(1);
        lines.pends.pend_line(BESIDE, on);
        let from = cycle32();
        let taken = || other.taken.load(SeqCst) == half.rings;
        if !until(LONG, taken) {
            half.long = half.long.saturating_add(1);
            let entries = other.beside.load(SeqCst);
            half.pending = half
                .pending
                .saturating_add(u32::from(lines.read_back(asked.door)));
            until(LOST, taken);
            half.moved = half
                .moved
                .saturating_add(other.beside.load(SeqCst).wrapping_sub(entries));
        }
        if !until(LOST, || other.taken.load(SeqCst) == half.rings) {
            half.lost = half.lost.saturating_add(1);
            lines.ring(asked.door, on);
            if until(LOST, || other.taken.load(SeqCst) == half.rings) {
                half.found = half.found.saturating_add(1);
            }
        }
        let waited = cycle32().since(from).count();
        half.slowest = half.slowest.max(waited);
        count(&mut half.waits, waited);
        until(LOST, || mine.beside.load(SeqCst) == half.pends);
        count(&mut half.own_waits, cycle32().since(from).count());
    }
    mine.over.store(1, SeqCst);
    until(STEP, || other.over.load(SeqCst) == 1);
    until(QUIET, || false);
    half.differing = differing(&before, &lines.stand());
    half.beside = mine.beside.load(SeqCst);
    half.entries = mine.entries.load(SeqCst);
    mine.ready.store(2, SeqCst);
    until(STEP, || other.ready.load(SeqCst) == 2);
    lines.close(on);
    half
}

/// Count `waited` by its length.
fn count(waits: &mut [u32; 8], waited: u32) {
    let of = Index::new(
        (waited / WAITED)
            .checked_ilog2()
            .map_or(0, |log| log as usize + 1),
    );
    let last = Index::constant::<7>();
    let of = of.unwrap_or(last);
    let place = of.slot(waits);
    *place = place.saturating_add(1);
}

/// The times that the two harts compare the count.
const COUNTS: u32 = 1_000;
/// The looks of hart 1 at its own words.
const LOOKS: u32 = 3;

/// Hart 1's part of [`windows`]: say what it reads of its own, each time that it is asked.
pub fn look(on: &OnHart<1>) -> bool {
    let lines = Lines::claim(on);
    (1..=LOOKS.wrapping_add(COUNTS)).all(|step| {
        let asked = step.wrapping_mul(2).wrapping_sub(1);
        if !until(STEP, || MEETING.turn.load(SeqCst) == asked) {
            return false;
        }
        MEETING.count.store(lines.words.now(), SeqCst);
        if step <= LOOKS {
            let own = lines.words.own_bell.read::<{ msip::OFFSET }>();
            MEETING.msip.store(own, SeqCst);
            for (at, line) in MEETING.lines.iter().zip(0..) {
                if let Ok(line) = Index::new(line) {
                    at.store(word(&lines.seen, line), SeqCst);
                }
            }
        }
        MEETING.turn.store(asked.wrapping_add(1), SeqCst);
        true
    })
}

pub fn begin_look() {
    MEETING.turn.store(0, SeqCst);
}

/// Read and write the words of the doors, hart 1 looking at its own meanwhile.
pub fn windows(on: &OnHart<0>) -> Windowed {
    let lines = Lines::claim(on);
    let mut step = 0_u32;
    let mut asked = || {
        step = step.wrapping_add(1);
        let turn = step.wrapping_mul(2);
        MEETING.turn.store(turn.wrapping_sub(1), SeqCst);
        until(STEP, || MEETING.turn.load(SeqCst) == turn)
    };
    let look = |lines: &Lines<0>, answered: bool| {
        let theirs: [u32; ip::COUNT] = core::array::from_fn(|line| {
            MEETING.lines.get(line).map_or(0, |line| line.load(SeqCst))
        });
        let [mine, window] = lines.stand();
        let pends = Index::get(MSIP);
        oer_hil_services_hart_1::Look {
            answered,
            own: lines.words.own_bell.read::<{ msip::OFFSET }>(),
            other: lines.words.other_bell.read::<{ msip::OFFSET }>(),
            theirs: MEETING.msip.load(SeqCst),
            line: theirs.get(pends).copied().unwrap_or(0),
            own_line: mine.get(pends).copied().unwrap_or(0),
            unlike: differing(&[window, window], &[theirs, window]),
        }
    };
    let answered = asked();
    let before = look(&lines, answered);
    lines
        .words
        .other_bell
        .write_shared::<{ msip::OFFSET }>(msip::MSIP_MASK);
    let _ = lines.words.other_bell.read::<{ msip::OFFSET }>();
    let answered = asked();
    let raised = look(&lines, answered);
    lines.words.other_bell.write_shared::<{ msip::OFFSET }>(0);
    let _ = lines.words.other_bell.read::<{ msip::OFFSET }>();
    let answered = asked();
    let lowered = look(&lines, answered);
    let (mut least, mut most) = (i32::MAX, i32::MIN);
    for _ in 0..COUNTS {
        let first = lines.words.now();
        if !asked() {
            break;
        }
        let last = lines.words.now();
        let count = MEETING.count.load(SeqCst);
        // What hart 1 read lies between them where the count is one.
        least = least.min(count.wrapping_sub(first).cast_signed());
        most = most.max(count.wrapping_sub(last).cast_signed());
    }
    Windowed {
        before,
        raised,
        lowered,
        after_first: least,
        after_last: most,
    }
}

/// How a hart that is held was rung.
pub struct Held<'h> {
    lines: Lines<0>,
    on: &'h OnHart<0>,
}

impl<'h> Held<'h> {
    /// Before the hart is held it stands ready.
    pub fn wait(on: &'h OnHart<0>) -> Option<Self> {
        until(STEP, || SIDE1.ready.load(SeqCst) == 1).then(|| Self {
            lines: Lines::claim(on),
            on,
        })
    }

    /// Ring it, and read the word back.
    pub fn ring(&self, door: Door) {
        SIDE1.number.store(1, SeqCst);
        fence_w_o();
        self.lines.ring(door, self.on);
        let _ = self.lines.read_back(door);
        // A fault of a store may come late.
        until(LOST, || false);
    }

    /// Whether the ring was taken, now or within a moment.
    pub fn taken(&self) -> bool {
        until(LOST, || SIDE1.taken.load(SeqCst) == 1)
    }
}
