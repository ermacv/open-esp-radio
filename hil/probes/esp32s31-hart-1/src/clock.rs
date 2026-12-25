//! The system timer's one latch, strobed and read by both harts without rest. The time of
//! every program is read so, on whichever hart it runs, and the driver's argument for two
//! harts rests on how the latch behaves between them.

use core::sync::atomic::{AtomicU32, Ordering};

use oer_hil_services_hart_1::ReadBy;
use oer_portable_machine_riscv::{HartCycles, cycle32, fence};
use oer_portable_time_values::CounterRate;
use oer_soc_espressif_esp32s31_hal::{peripherals::system_timer, system::boot::CPLL};
use oer_soc_espressif_esp32s31_pac::systimer::{SystimerCounter, SystimerCounterClaim};
use oer_soc_espressif_family_drivers_system_timer::{CounterLatch, read};

/// The hart's cycles of one count: both clocks are made of one crystal.
const CYCLES_A_COUNT: u32 = {
    let cycles = CounterRate::<HartCycles>::new(CPLL).micro_up().count();
    let [a, b, c, d, ..] = system_timer::TICKS_PER_MICROSECOND.to_le_bytes();
    let counts = u32::from_le_bytes([a, b, c, d]);
    if !cycles.is_multiple_of(counts) {
        panic!("a count is a whole number of the hart's cycles");
    }
    cycles / counts
};

/// The probe's second claim of the counter's latch.
pub struct Latch(SystimerCounter);

impl Latch {
    pub fn claim() -> Self {
        #[expect(
            unsafe_code,
            clippy::disallowed_methods,
            reason = "the probe's second claim of the counter's latch, which every context may strobe"
        )]
        // SAFETY: the words are the root's, whose owner the time driver holds; the letter of
        // `assume_owned`'s contract is not kept. The part is `shared`: every context strobes
        // its one trigger and reads its values, as this claim does, and no word of it is
        // stored otherwise. The block is volatile accesses at fixed addresses with no
        // reference to memory.
        let words = unsafe { oer_portable_machine_mmio::assume_owned::<SystimerCounterClaim>() };
        Self(SystimerCounter::new(words))
    }
}

impl CounterLatch for Latch {
    #[inline(always)]
    fn update(&self) {
        self.0.trigger_unit0_op_timer_unit0_update();
    }
    #[inline(always)]
    fn valid(&self) -> bool {
        self.0.read_unit0_op().timer_unit0_value_valid()
    }
    #[inline(always)]
    fn high(&self) -> u32 {
        self.0.read_unit0_value_hi().timer_unit0_value_hi().get()
    }
    #[inline(always)]
    fn low(&self) -> u32 {
        self.0.read_unit0_value_lo().timer_unit0_value_lo()
    }
}

/// The low word of what each hart read last. A run lasts a second and the word 268, so two
/// readings are told apart by their distance.
pub struct Seen {
    pub by_hart0: &'static AtomicU32,
    pub by_hart1: &'static AtomicU32,
}

impl Seen {
    /// Begin a run: neither hart has read anything after now.
    pub fn begin(&self) {
        let latch = Latch::claim();
        let now = low(read(&latch).unwrap_or_else(|unverified| unverified.floor));
        for word in [self.by_hart0, self.by_hart1] {
            // ORDERING: Relaxed: hart 1 is asked over an exchange after this.
            word.store(now, Ordering::Relaxed);
        }
    }
}

/// Whether the count `later` is before `earlier`.
const fn is_before(later: u32, earlier: u32) -> bool {
    later.wrapping_sub(earlier) > u32::MAX / 2
}

/// Read the counter until `is_over` of the reads so far, and compare each reading with the
/// one before it, with the last the other hart had finished before this began (`theirs`),
/// and with the hart's own cycles.
#[inline(never)]
pub fn read_on(mine: &AtomicU32, theirs: &AtomicU32, is_over: impl Fn(u32) -> bool) -> ReadBy {
    let latch = Latch::claim();
    let mut all = ReadBy {
        reads: 0,
        unverified: 0,
        back: 0,
        behind: 0,
        ahead: 0,
        longest_cycles: 0,
    };
    let began = cycle32();
    let mut before = (began, count(&latch, &mut all));
    while !is_over(all.reads) {
        // ORDERING: Acquire: with the other's `Release`, its reading was over before this one
        // begins, in memory and at the latch: the strobe below is an access to a device,
        // which no order of memory holds, so a full fence follows.
        let other = theirs.load(Ordering::Acquire);
        fence();
        let began = cycle32();
        let now = count(&latch, &mut all);
        let ended = cycle32();
        fence();
        // ORDERING: Release: as above.
        mine.store(now, Ordering::Release);
        all.reads = all.reads.wrapping_add(1);
        all.longest_cycles = all.longest_cycles.max(ended.since(began).count());
        let (then, last) = before;
        if is_before(now, last) {
            all.back = all.back.wrapping_add(1);
        } else {
            // A count more than the cycles hold is one the counter had not reached.
            let held = ended.since(then).count() / CYCLES_A_COUNT;
            if now.wrapping_sub(last) > held.saturating_add(1) {
                all.ahead = all.ahead.wrapping_add(1);
            }
        }
        if is_before(now, other) {
            all.behind = all.behind.wrapping_add(1);
        }
        before = (began, now);
    }
    all
}

/// The low word of the count as the time driver reads it.
#[inline(always)]
fn count(latch: &Latch, all: &mut ReadBy) -> u32 {
    low(read(latch).unwrap_or_else(|unverified| {
        all.unverified = all.unverified.wrapping_add(1);
        unverified.floor
    }))
}

const fn low(count: u64) -> u32 {
    let [a, b, c, d, ..] = count.to_le_bytes();
    u32::from_le_bytes([a, b, c, d])
}
