use core::cell::RefCell;
use std::{rc::Rc, vec, vec::Vec};

use oer_portable_bounded::Index;
use oer_portable_clock::Clock;
use oer_portable_command_port::{
    AddressPhase, CommandPort, Data, Dummy, INPUT_WORDS, Input, Opcode, SpiMode, Transaction,
};
use oer_portable_time::{Duration, Instant};
use oer_portable_time_virtual::VirtualClock;

use super::Ticking;
use crate::{
    Access, BootFailure, FlashFailure, WaitFailure,
    cache::{FetchSuspendRegisters, SuspendWaits},
    flash::{
        FlashClockRegisters, FlashGeometry, FlashPort, FlashReader, FlashStart, FlashTiming,
        FlashTimingRegisters, StartOwners, TUNING_PAGE_BYTES, TUNING_SCRATCH_WORDS, TuningOwners,
        TuningRegion, TuningWaits, XipWindow, page_count, read, select_window, take, tune,
    },
    wait::{BootBudget, BootDeadline, BootWait},
};

const CAPACITY: u32 = 1024 * 1024;

const GEOMETRY: FlashGeometry = FlashGeometry { capacity: CAPACITY };

const COMMAND: BootWait = const {
    match BootWait::new("flash-command", Duration::from_micros(50)) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
};

const SUSPEND: SuspendWaits = SuspendWaits {
    autoload: const {
        match BootWait::new("icache-autoload", Duration::from_micros(20)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    preload: const {
        match BootWait::new("icache-preload", Duration::from_micros(20)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    sync: const {
        match BootWait::new("cache-sync-idle", Duration::from_micros(20)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    lock: const {
        match BootWait::new("cache-lock-idle", Duration::from_micros(20)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    freeze: const {
        match BootWait::new("icache-freeze", Duration::from_micros(20)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    thaw: const {
        match BootWait::new("icache-thaw", Duration::from_micros(20)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
};

const WAITS: TuningWaits = TuningWaits {
    command: COMMAND,
    suspend: SUSPEND,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Op {
    /// A transaction set up once no command ran, and started: its address
    /// and its input's bytes.
    Read(u32, u32),
    SelectClock,
    SelectInput,
    Apply(u8, bool),
    RestoreClock,
    RestoreTiming,
    Suspend,
    Resume,
    StartClock(u8),
    StartChipSelect(u8),
}

/// The flash, its controllers, its clock and the cache's fetch, one model
/// the owners share: a direct read at a candidate timing outside
/// `direct_good`, or a cached read at one outside `cache_good`, returns
/// corrupted words.
struct Model {
    clock: Rc<VirtualClock>,
    memory: Vec<u32>,
    status_mode_bits: bool,
    log: Vec<Op>,
    takes: Option<Duration>,
    running_until: Option<Instant>,
    buffer: [u32; 16],
    tuned_clock: bool,
    port_timing: Option<u8>,
    cache_timing: Option<u8>,
    direct_good: u16,
    cache_good: u16,
    fetch_suspended: bool,
    frozen: bool,
    xip_reads: Vec<usize>,
    /// The suspensions begun so far.
    suspends: usize,
    /// Every suspension after the first never sees the cache sync idle.
    fail_resuspend: bool,
    /// The flash clock's source: 0 is the take's.
    start_clock: u8,
    /// The chip-select times: 0 are the take's.
    chip_select: u8,
}

impl Model {
    /// Whether a command of the command word runs.
    fn running(&self) -> bool {
        let now = self.clock.now();
        self.running_until.is_some_and(|until| now < until)
    }
}

type Shared = Rc<RefCell<Model>>;

fn model(clock: &Rc<VirtualClock>) -> Shared {
    let memory = (0..CAPACITY / 4)
        .map(|index| index.wrapping_mul(0x9e37_79b9) ^ 0x5a5a_5a5a)
        .collect();
    Rc::new(RefCell::new(Model {
        clock: Rc::clone(clock),
        memory,
        status_mode_bits: false,
        log: Vec::new(),
        takes: Some(Duration::from_micros(2)),
        running_until: None,
        buffer: [0; 16],
        tuned_clock: false,
        port_timing: None,
        cache_timing: None,
        direct_good: 0,
        cache_good: 0,
        fetch_suspended: false,
        frozen: false,
        xip_reads: Vec::new(),
        suspends: 0,
        fail_resuspend: false,
        start_clock: 0,
        chip_select: 0,
    }))
}

fn corrupt(word: u32, timing: Option<u8>, good: u16, tuned: bool) -> u32 {
    match timing {
        Some(index) if tuned && good & (1 << index) == 0 => !word,
        _ => word,
    }
}

struct Port(Shared);

/// The port under a deadline: a transaction waits for no command to run,
/// starts, and waits for its end, each under the wait.
struct Transacting<'a, C: Clock + ?Sized> {
    model: &'a Shared,
    deadline: &'a BootDeadline<'a, C>,
}

/// The data words of the transaction that ended.
struct Ended([u32; INPUT_WORDS]);

impl Input for Ended {
    fn word(&self, index: Index<INPUT_WORDS>) -> u32 {
        self.0[index.get()]
    }
}

impl<C: Clock + ?Sized> CommandPort for Transacting<'_, C> {
    type Mode = SpiMode;
    type Wait = BootWait;
    type Exhausted = WaitFailure;
    type Ended<'a>
        = Ended
    where
        Self: 'a;

    fn transact(
        &mut self,
        transaction: &Transaction<SpiMode>,
        wait: BootWait,
    ) -> Result<Ended, WaitFailure> {
        let model = self.model;
        self.deadline
            .poll(wait, || (!model.borrow().running()).then_some(()))?;
        let AddressPhase::Bits { value: address, .. } = transaction.address else {
            panic!("the boot's read has an address");
        };
        let Data::In { last_bit } = transaction.data else {
            panic!("the boot's read reads");
        };
        let bytes = (last_bit.to_u32() + 1) / 8;
        {
            let mut model = model.borrow_mut();
            let now = model.clock.now();
            model.log.push(Op::Read(address, bytes));
            model.running_until =
                Some(model.takes.map_or(Instant::from_micros(u64::MAX), |takes| {
                    now.saturating_add(takes)
                }));
            let first = (address / 4) as usize;
            for index in 0..(bytes / 4) as usize {
                let word = model.memory[first + index];
                model.buffer[index] = corrupt(
                    word,
                    model.port_timing,
                    model.direct_good,
                    model.tuned_clock,
                );
            }
        }
        self.deadline
            .poll(wait, || (!model.borrow().running()).then_some(()))?;
        Ok(Ended(model.borrow().buffer))
    }
}

impl FlashPort for Port {
    type Block = Shared;

    fn command_port(&mut self, _: Access<'_>) -> &mut Shared {
        &mut self.0
    }
}

/// The reader the tests read by: a DIO read of the model's flash.
struct Reader;

impl FlashReader for Reader {
    type Block = Shared;
    type Mode = SpiMode;
    type Port<'a, C: Clock + ?Sized + 'a> = Transacting<'a, C>;

    fn port<'a, C: Clock + ?Sized>(
        block: &'a mut Shared,
        deadline: &'a BootDeadline<'a, C>,
    ) -> Transacting<'a, C> {
        Transacting {
            model: block,
            deadline,
        }
    }

    fn read(address: u32, last_bit: Index<{ INPUT_WORDS * 32 }>) -> Transaction<SpiMode> {
        Transaction {
            mode: SpiMode::DualIo,
            opcode: Opcode::constant::<8, 0xbb>(),
            address: AddressPhase::Bits {
                last_bit: Index::constant::<27>(),
                value: address,
            },
            dummy: Dummy::constant::<2>(),
            data: Data::In { last_bit },
        }
    }

    fn status_sends_mode_bits(block: &Shared) -> bool {
        block.borrow().status_mode_bits
    }
}

impl FlashTimingRegisters for Port {
    type ChipSelect = u8;
    const START_CHIP_SELECT: u8 = 0;
    fn chip_select(&self, _: Access<'_>) -> u8 {
        self.0.borrow().chip_select
    }
    fn set_chip_select(&mut self, _: Access<'_>, times: u8) {
        let mut model = self.0.borrow_mut();
        assert!(
            model.fetch_suspended,
            "the chip-select times change with fetch running"
        );
        model.log.push(Op::StartChipSelect(times));
        model.chip_select = times;
    }
    type Timing = u8;
    type Saved = ();
    fn save_timing(&self, _: Access<'_>) {}
    fn select_tuning_input(&mut self, _: Access<'_>) {
        self.0.borrow_mut().log.push(Op::SelectInput);
    }
    fn apply_timing(&mut self, _: Access<'_>, timing: u8, cache: bool) {
        let mut model = self.0.borrow_mut();
        model.log.push(Op::Apply(timing, cache));
        model.port_timing = Some(timing);
        if cache {
            model.cache_timing = Some(timing);
        }
    }
    fn restore_timing(&mut self, _: Access<'_>, (): ()) {
        let mut model = self.0.borrow_mut();
        assert!(
            model.fetch_suspended,
            "the timing changes with fetch running"
        );
        model.log.push(Op::RestoreTiming);
        model.port_timing = None;
        model.cache_timing = None;
    }
}

struct FlashClock(Shared);

impl FlashClockRegisters for FlashClock {
    type Start = u8;
    const START: u8 = 0;
    fn start_clock(&self, _: Access<'_>) -> u8 {
        self.0.borrow().start_clock
    }
    fn set_start_clock(&mut self, _: Access<'_>, start: u8) {
        let mut model = self.0.borrow_mut();
        assert!(
            model.fetch_suspended,
            "the clock changes with fetch running"
        );
        model.log.push(Op::StartClock(start));
        model.start_clock = start;
    }
    type Saved = ();
    fn save_clock(&self, _: Access<'_>) {}
    fn select_tuning_clock(&mut self, _: Access<'_>) {
        let mut model = self.0.borrow_mut();
        model.log.push(Op::SelectClock);
        model.tuned_clock = true;
    }
    fn restore_clock(&mut self, _: Access<'_>, (): ()) {
        let mut model = self.0.borrow_mut();
        assert!(
            model.fetch_suspended,
            "the clock changes with fetch running"
        );
        model.log.push(Op::RestoreClock);
        model.tuned_clock = false;
    }
}

/// The cache's fetch: every idle flag reads idle at once, except the
/// cache sync after the first suspension when `fail_resuspend` is set.
struct Fetch(Shared);

impl FetchSuspendRegisters for Fetch {
    fn shut_fetch(&mut self, _: Access<'_>, shut: bool) {
        let mut model = self.0.borrow_mut();
        model.log.push(if shut { Op::Suspend } else { Op::Resume });
        model.fetch_suspended = shut;
        if shut {
            model.suspends += 1;
        }
    }
    fn autoload_enabled(&self, _: Access<'_>) -> bool {
        false
    }
    fn set_autoload(&mut self, _: Access<'_>, _: bool) {}
    fn autoload_done(&self, _: Access<'_>) -> bool {
        true
    }
    fn preload_done(&self, _: Access<'_>) -> bool {
        true
    }
    fn sync_done(&self, _: Access<'_>) -> bool {
        let model = self.0.borrow();
        !(model.fail_resuspend && model.suspends > 1)
    }
    fn lock_done(&self, _: Access<'_>) -> bool {
        true
    }
    fn select_freeze_mode_zero(&mut self, _: Access<'_>) {}
    fn set_freeze(&mut self, _: Access<'_>, frozen: bool) {
        self.0.borrow_mut().frozen = frozen;
    }
    fn freeze_done(&self, _: Access<'_>) -> bool {
        self.0.borrow().frozen
    }
}

/// The tuning region's XIP mapping at physical `base`; a word is read
/// only with fetch running, and once.
struct Xip {
    model: Shared,
    base: u32,
}

impl XipWindow for Xip {
    fn word(&self, index: usize) -> Result<u32, FlashFailure> {
        let mut model = self.model.borrow_mut();
        assert!(
            !model.fetch_suspended,
            "XIP is read only with fetch running"
        );
        assert!(
            !model.xip_reads.contains(&index),
            "each XIP word is read once, cold"
        );
        model.xip_reads.push(index);
        let word = model.memory[(self.base / 4) as usize + index];
        Ok(corrupt(
            word,
            model.cache_timing,
            model.cache_good,
            model.tuned_clock,
        ))
    }
}

fn budget() -> BootBudget {
    BootBudget::below(Duration::from_millis(500), Duration::from_secs(9)).expect("below")
}

fn ops(model: &Shared) -> Vec<Op> {
    model.borrow().log.clone()
}

fn read_words(model: &Shared, address: u32, words: usize) -> Result<Vec<u32>, BootFailure> {
    let clock = Rc::clone(&model.borrow().clock);
    let ticking = Ticking::new(&clock);
    let deadline = BootDeadline::start(&ticking, budget());
    let mut port = Port(Rc::clone(model));
    let mut destination = vec![0; words];
    read::<Reader, _, _>(
        &mut port,
        GEOMETRY,
        address,
        &mut destination,
        COMMAND,
        &deadline,
    )
    .map(|()| destination)
}

#[test]
fn a_read_sends_the_boot_s_read_once_per_sixty_four_bytes() {
    let clock = Rc::new(VirtualClock::new());
    let model = model(&clock);
    let words = read_words(&model, 0x100, 40).expect("reads");
    assert_eq!(words, model.borrow().memory[0x40..0x40 + 40]);
    assert_eq!(
        ops(&model),
        [
            Op::Read(0x100, 64),
            Op::Read(0x140, 64),
            Op::Read(0x180, 32),
        ]
    );
}

#[test]
fn a_read_outside_the_flash_misaligned_or_with_status_mode_bits_writes_nothing() {
    let clock = Rc::new(VirtualClock::new());
    let model = model(&clock);
    assert_eq!(
        read_words(&model, 2, 1),
        Err(BootFailure::Flash(FlashFailure::Misaligned))
    );
    assert_eq!(
        read_words(&model, CAPACITY - 4, 2),
        Err(BootFailure::Flash(FlashFailure::OutsideFlash))
    );
    assert_eq!(
        read_words(&model, u32::MAX - 3, 2),
        Err(BootFailure::Flash(FlashFailure::OutsideFlash))
    );
    model.borrow_mut().status_mode_bits = true;
    assert_eq!(
        read_words(&model, 0, 1),
        Err(BootFailure::Flash(FlashFailure::StatusModeBits))
    );
    assert_eq!(ops(&model), []);
}

#[test]
fn a_read_waits_for_a_running_command_and_a_command_that_never_ends_is_a_named_timeout() {
    let clock = Rc::new(VirtualClock::new());
    let model = model(&clock);
    model.borrow_mut().running_until = Some(clock.now().saturating_add(Duration::from_micros(30)));
    assert_eq!(
        read_words(&model, 0, 2).expect("reads after the running command"),
        model.borrow().memory[..2]
    );
    model.borrow_mut().takes = None;
    assert_eq!(
        read_words(&model, 0, 2),
        Err(BootFailure::Wait(WaitFailure::TimedOut("flash-command")))
    );
    // A command that never ends before the read: nothing is configured.
    let before = ops(&model).len();
    assert_eq!(
        read_words(&model, 0, 2),
        Err(BootFailure::Wait(WaitFailure::TimedOut("flash-command")))
    );
    assert_eq!(ops(&model).len(), before, "no word of the read is written");
}

#[test]
fn the_tuning_region_holds_whole_pages_inside_the_flash_and_the_address_space() {
    let region = |physical_start, virtual_start, bytes| TuningRegion {
        physical_start,
        virtual_start,
        bytes,
    };
    let capacity = 16 * 1024 * 1024;
    for candidates in [0, 17, usize::MAX] {
        assert_eq!(
            page_count(region(0, 0x4200_0000, 16 * 4096), capacity, candidates),
            None
        );
    }
    assert_eq!(
        page_count(region(0x10000, 0x4201_0000, 16 * 4096), capacity, 12),
        Some(16)
    );
    assert_eq!(
        page_count(region(0, 0x4200_0000, 15 * 4096 - 1), capacity, 12),
        None
    );
    assert_eq!(
        page_count(region(0, 0x4200_0000, 15 * 4096 + 128), capacity, 12),
        Some(15)
    );
    assert_eq!(
        page_count(region(0, 0x4200_0000, u32::MAX), capacity, 12),
        Some(31)
    );
    assert_eq!(
        page_count(region(4096, 0x4200_0000, 15 * 4096), 15 * 4096, 12),
        None
    );
    assert_eq!(
        page_count(region(1, 0x4200_0000, 16 * 4096), capacity, 12),
        None
    );
    assert_eq!(
        page_count(region(0, 0x4200_0001, 16 * 4096), capacity, 12),
        None
    );
    assert_eq!(page_count(region(0, !4095, 16 * 4096), capacity, 12), None);
    assert_eq!(
        page_count(region(!4095, 0x4200_0000, 16 * 4096), u32::MAX, 12),
        None
    );
}

#[test]
fn the_window_is_the_middle_of_the_first_longest_run_of_three() {
    assert_eq!(select_window(0, 12), None);
    assert_eq!(select_window(0b110_1101_1011, 12), None);
    assert_eq!(select_window(0xf000, 12), None, "beyond the candidates");
    assert_eq!(select_window(0b111, 12), Some(1));
    assert_eq!(select_window(0b1111 << 8, 12), Some(10));
    assert_eq!(select_window(0b1111_0111, 12), Some(6));
    assert_eq!(select_window(0b111_0111, 12), Some(1));
}

const TIMINGS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const REGION_BASE: u32 = 0x2_0000;
const REGION: TuningRegion = TuningRegion {
    physical_start: REGION_BASE,
    virtual_start: 0x4202_0000,
    bytes: 16 * TUNING_PAGE_BYTES,
};

fn tune_on(model: &Shared, region: TuningRegion) -> Result<FlashTiming, BootFailure> {
    let xip = Xip {
        model: Rc::clone(model),
        base: region.physical_start,
    };
    tune_with_xip(model, region, &xip)
}

fn tune_with_xip(
    model: &Shared,
    region: TuningRegion,
    xip: &impl XipWindow,
) -> Result<FlashTiming, BootFailure> {
    let clock = Rc::clone(&model.borrow().clock);
    let ticking = Ticking::new(&clock);
    let deadline = BootDeadline::start(&ticking, budget());
    let mut port = Port(Rc::clone(model));
    let mut flash_clock = FlashClock(Rc::clone(model));
    let mut fetch = Fetch(Rc::clone(model));
    let mut scratch = vec![0; TUNING_SCRATCH_WORDS];
    tune::<Reader, _, _, _, _, _>(
        TuningOwners {
            flash: &mut port,
            clock: &mut flash_clock,
            cache: &mut fetch,
            xip,
        },
        GEOMETRY,
        region,
        &TIMINGS,
        &mut scratch,
        WAITS,
        &deadline,
    )
}

fn without_reads(ops: &[Op]) -> Vec<Op> {
    ops.iter()
        .copied()
        .filter(|op| !matches!(op, Op::Read(..)))
        .collect()
}

#[test]
fn the_sweep_applies_the_middle_of_the_candidates_that_pass_both_reads() {
    let clock = Rc::new(VirtualClock::new());
    let model = model(&clock);
    model.borrow_mut().direct_good = 0b1_1111_1000; // 3..=8
    model.borrow_mut().cache_good = 0b11_1111_0000; // 4..=9
    assert_eq!(
        tune_on(&model, REGION),
        Ok(FlashTiming {
            index: 6,
            direct_mask: 0b1_1111_1000,
            cache_mask: 0b1_1111_0000,
        })
    );
    let ops = without_reads(&ops(&model));
    let mut expected = vec![Op::Suspend, Op::SelectClock, Op::SelectInput];
    expected.extend(TIMINGS.iter().map(|&timing| Op::Apply(timing, false)));
    for candidate in 3..=8 {
        expected.extend([Op::Apply(candidate, true), Op::Resume, Op::Suspend]);
    }
    expected.extend([Op::Apply(6, true), Op::Resume]);
    assert_eq!(ops, expected);
    let model = model.borrow();
    assert!(!model.fetch_suspended);
    assert!(model.tuned_clock, "the tuned clock stays");
    // Each candidate that passed the direct read read its own page (the
    // one that fails through the cache stops at its first word); the four
    // pages no candidate read were verified at the chosen timing.
    assert_eq!(model.xip_reads.len(), (5 + 4) * 1024 + 1);
}

#[test]
fn no_stable_window_restores_the_clock_and_the_timing_and_resumes_fetch() {
    let clock = Rc::new(VirtualClock::new());
    let model = model(&clock);
    model.borrow_mut().direct_good = 0b11;
    model.borrow_mut().cache_good = 0b11;
    assert_eq!(
        tune_on(&model, REGION),
        Err(BootFailure::Flash(FlashFailure::NoStableWindow))
    );
    let ops = without_reads(&ops(&model));
    assert_eq!(
        &ops[ops.len() - 3..],
        [Op::RestoreClock, Op::RestoreTiming, Op::Resume]
    );
    let model = model.borrow();
    assert!(!model.fetch_suspended);
    assert!(!model.tuned_clock);
    assert_eq!(model.cache_timing, None);
}

#[test]
fn a_page_that_reads_back_otherwise_at_the_chosen_timing_rolls_back() {
    let clock = Rc::new(VirtualClock::new());
    let model = model(&clock);
    model.borrow_mut().direct_good = 0b1111_1111_1111;
    model.borrow_mut().cache_good = 0b1111_1111_1111;
    // The first verification page's flash changes after the reference
    // read: it no longer matches through the cache.
    let clock_for_hook = Rc::clone(&clock);
    let region = REGION;
    let result = {
        let ticking = Ticking::new(&clock_for_hook);
        let deadline = BootDeadline::start(&ticking, budget());
        let mut port = Port(Rc::clone(&model));
        let mut flash_clock = FlashClock(Rc::clone(&model));
        let mut fetch = Fetch(Rc::clone(&model));
        let xip = Changed(Xip {
            model: Rc::clone(&model),
            base: region.physical_start,
        });
        let mut scratch = vec![0; TUNING_SCRATCH_WORDS];
        tune::<Reader, _, _, _, _, _>(
            TuningOwners {
                flash: &mut port,
                clock: &mut flash_clock,
                cache: &mut fetch,
                xip: &xip,
            },
            GEOMETRY,
            region,
            &TIMINGS,
            &mut scratch,
            WAITS,
            &deadline,
        )
    };
    assert_eq!(result, Err(BootFailure::Flash(FlashFailure::CacheMismatch)));
    let ops = without_reads(&ops(&model));
    assert_eq!(
        &ops[ops.len() - 4..],
        [Op::Suspend, Op::RestoreClock, Op::RestoreTiming, Op::Resume]
    );
    assert!(!model.borrow().tuned_clock);
}

/// An XIP window whose first page reads one word otherwise.
struct Changed(Xip);

impl XipWindow for Changed {
    fn word(&self, index: usize) -> Result<u32, FlashFailure> {
        let word = self.0.word(index)?;
        Ok(if index == 0 { !word } else { word })
    }
}

struct RefusingXip {
    inner: Xip,
    at: usize,
}

impl XipWindow for RefusingXip {
    fn word(&self, index: usize) -> Result<u32, FlashFailure> {
        if index == self.at {
            Err(FlashFailure::XipOutside {
                index,
                words: self.at,
            })
        } else {
            self.inner.word(index)
        }
    }
}

#[test]
fn a_refused_xip_read_preserves_its_bounds_and_rolls_back_both_sweep_phases() {
    // Candidate pages begin at page four. Page zero is only read during
    // final verification, after applying the selected timing.
    for at in [4 * 1024, 0] {
        let clock = Rc::new(VirtualClock::new());
        let model = model(&clock);
        model.borrow_mut().direct_good = 0xfff;
        model.borrow_mut().cache_good = 0xfff;
        let xip = RefusingXip {
            inner: Xip {
                model: Rc::clone(&model),
                base: REGION.physical_start,
            },
            at,
        };
        assert_eq!(
            tune_with_xip(&model, REGION, &xip),
            Err(BootFailure::Flash(FlashFailure::XipOutside {
                index: at,
                words: at,
            }))
        );
        let ops = without_reads(&ops(&model));
        assert_eq!(
            &ops[ops.len() - 4..],
            [Op::Suspend, Op::RestoreClock, Op::RestoreTiming, Op::Resume]
        );
        let model = model.borrow();
        assert!(!model.tuned_clock);
        assert!(!model.fetch_suspended);
        assert!(!model.xip_reads.contains(&at));
    }
}

#[test]
fn a_region_without_a_page_per_candidate_and_three_more_is_refused_unswept() {
    let clock = Rc::new(VirtualClock::new());
    let model = model(&clock);
    let small = TuningRegion {
        bytes: 14 * TUNING_PAGE_BYTES,
        ..REGION
    };
    assert_eq!(
        tune_on(&model, small),
        Err(BootFailure::Flash(FlashFailure::TuningRegion))
    );
    assert_eq!(ops(&model), []);
}

#[test]
fn a_rollback_that_cannot_suspend_fetch_again_leaves_the_clock_and_the_timing_and_fails() {
    let clock = Rc::new(VirtualClock::new());
    let model = model(&clock);
    model.borrow_mut().direct_good = 0xfff;
    model.borrow_mut().cache_good = 0xfff;
    // The suspension after the first cached read times out, and so does
    // the rollback's.
    model.borrow_mut().fail_resuspend = true;
    assert_eq!(
        tune_on(&model, REGION),
        Err(BootFailure::Flash(FlashFailure::RollbackUnsuspended))
    );
    let ops = without_reads(&ops(&model));
    assert!(
        !ops.iter()
            .any(|op| matches!(op, Op::RestoreClock | Op::RestoreTiming)),
        "{ops:?}"
    );
    let model = model.borrow();
    assert!(model.tuned_clock, "the clock stays at the sweep's");
    assert!(model.suspends >= 3, "the rollback tried to suspend fetch");
}

fn take_on(model: &Shared) -> Result<FlashStart, BootFailure> {
    let clock = Rc::clone(&model.borrow().clock);
    let ticking = Ticking::new(&clock);
    let deadline = BootDeadline::start(&ticking, budget());
    take(
        StartOwners {
            flash: &mut Port(Rc::clone(model)),
            clock: &mut FlashClock(Rc::clone(model)),
            cache: &mut Fetch(Rc::clone(model)),
        },
        SUSPEND,
        &deadline,
    )
}

#[test]
fn a_take_that_finds_its_clock_and_chip_select_writes_nothing() {
    let clock = Rc::new(VirtualClock::new());
    let model = model(&clock);
    assert_eq!(take_on(&model), Ok(FlashStart::Kept));
    assert_eq!(ops(&model), []);
}

#[test]
fn a_take_that_finds_either_word_otherwise_writes_both_under_a_suspended_fetch() {
    for (found_clock, found_chip_select) in [(2, 0), (0, 3), (2, 3)] {
        let clock = Rc::new(VirtualClock::new());
        let model = model(&clock);
        {
            let mut model = model.borrow_mut();
            model.start_clock = found_clock;
            model.chip_select = found_chip_select;
        }
        assert_eq!(take_on(&model), Ok(FlashStart::SetUp));
        assert_eq!(
            ops(&model),
            [
                Op::Suspend,
                Op::StartClock(0),
                Op::StartChipSelect(0),
                Op::Resume,
            ],
            "found clock {found_clock}, chip select {found_chip_select}"
        );
        assert!(!model.borrow().fetch_suspended);
        assert_eq!(take_on(&model), Ok(FlashStart::Kept), "a second take");
    }
}

#[test]
fn a_take_whose_fetch_will_not_suspend_writes_neither_word_and_fails() {
    let clock = Rc::new(VirtualClock::new());
    let model = model(&clock);
    {
        let mut model = model.borrow_mut();
        model.start_clock = 2;
        // The next suspension counts as a second one, whose sync never ends.
        model.suspends = 1;
        model.fail_resuspend = true;
    }
    assert_eq!(
        take_on(&model),
        Err(BootFailure::Wait(WaitFailure::TimedOut("cache-sync-idle")))
    );
    assert!(
        !ops(&model)
            .iter()
            .any(|op| matches!(op, Op::StartClock(_) | Op::StartChipSelect(_)))
    );
    assert!(!model.borrow().fetch_suspended);
    assert_eq!(model.borrow().start_clock, 2);
}
