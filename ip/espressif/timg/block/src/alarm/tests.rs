use core::cell::{Cell, RefCell};
use std::{vec, vec::Vec};

use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::Instant;
use oer_portable_values_counter::Hertz;

use crate::registers::{SIZE, int_ena_timers::T0IntEna, t0config};

use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Operation {
    Stop,
    Enable,
    Mask,
    Discard,
    Observe,
    ClearTimer0,
    Load(u64),
    Start,
}

// Virtual hardware is external to its two software owners. It models the
// sourced RAW/ST/ENA/CLR effects; reload is an IDF assumption, not a silicon test.
struct Hardware {
    clock: VirtualClock,
    start: Cell<Instant>,
    interval: Cell<u64>,
    running: Cell<bool>,
    start_elapsed: Cell<u64>,
    armed: Cell<bool>,
    timer0_pending: Cell<bool>,
    timer1_pending: Cell<bool>,
    watchdog_pending: Cell<bool>,
    enabled: Cell<bool>,
    operations: RefCell<Vec<Operation>>,
}

struct Program<'a>(&'a Hardware);
struct Interrupt<'a>(&'a Hardware);

impl Hardware {
    fn new() -> Self {
        let clock = VirtualClock::new();
        Self {
            start: Cell::new(clock.now()),
            clock,
            interval: Cell::new(0),
            running: Cell::new(false),
            start_elapsed: Cell::new(0),
            armed: Cell::new(false),
            timer0_pending: Cell::new(false),
            timer1_pending: Cell::new(false),
            watchdog_pending: Cell::new(false),
            enabled: Cell::new(false),
            operations: RefCell::new(Vec::new()),
        }
    }

    fn owners(&self) -> (Program<'_>, Interrupt<'_>) {
        (Program(self), Interrupt(self))
    }

    fn update(&self) {
        if self.running.get()
            && self.armed.get()
            && self.clock.now().as_micros() - self.start.get().as_micros() >= self.interval.get()
        {
            self.timer0_pending.set(true);
            self.armed.set(false);
        }
    }

    fn advance(&self, micros: u64) {
        self.clock
            .advance(Duration::from_micros(micros))
            .expect("virtual test time fits");
        self.update();
    }

    fn record(&self, operation: Operation) {
        self.operations.borrow_mut().push(operation);
    }
}

impl ProgramRegisters for Program<'_> {
    fn stop(&mut self) {
        self.0.update();
        self.0.running.set(false);
        self.0.armed.set(false);
        self.0.record(Operation::Stop);
    }

    fn enable(&mut self) {
        self.0.enabled.set(true);
        self.0.record(Operation::Enable);
    }

    fn mask(&mut self) {
        self.0.enabled.set(false);
        self.0.record(Operation::Mask);
    }

    fn discard(&mut self) {
        self.0.timer0_pending.set(false);
        self.0.record(Operation::Discard);
    }

    fn load(&mut self, target: Target) {
        self.0.interval.set(target.count());
        self.0.record(Operation::Load(target.count()));
    }

    fn start(&mut self) {
        self.0.start.set(self.0.clock.now());
        self.0.running.set(true);
        self.0.armed.set(true);
        self.0.record(Operation::Start);
        self.0.advance(self.0.start_elapsed.get());
    }
}

impl InterruptRegisters for Interrupt<'_> {
    fn observe(&self) -> Observation {
        self.0.update();
        self.0.record(Operation::Observe);
        match (self.0.timer0_pending.get(), self.0.enabled.get()) {
            (true, true) => Observation::Raised,
            (true, false) => Observation::Masked,
            (false, _) => Observation::Quiet,
        }
    }

    fn clear_timer0(&mut self) {
        self.0.timer0_pending.set(false);
        self.0.record(Operation::ClearTimer0);
    }
}

impl Interrupt<'_> {
    fn timer1_pending(&self) -> bool {
        self.0.timer1_pending.get()
    }
    fn watchdog_pending(&self) -> bool {
        self.0.watchdog_pending.get()
    }
}

/// The alarm on: its lane enabled, nothing armed.
fn on(hardware: &Hardware) -> (Program<'_>, Interrupt<'_>) {
    let (mut program, irq) = hardware.owners();
    begin(&mut program);
    (program, irq)
}

const fn micros(micros: u64) -> Target {
    Target::after_start(Duration::from_micros(micros))
}

#[test]
fn expiry_is_one_shot_and_irq_acknowledgement_does_not_rearm_or_stop_program() {
    let hardware = Hardware::new();
    let (mut program, mut irq) = on(&hardware);
    arm(&mut program, micros(40));
    hardware.advance(39);
    assert!(!irq.observe().came());
    hardware.advance(1);
    assert!(irq.observe() == Observation::Raised);
    assert!(!hardware.armed.get() && hardware.running.get());
    hardware.advance(100);
    assert!(
        irq.observe() == Observation::Raised,
        "unacknowledged pending repeats"
    );
    assert!(acknowledge(&mut irq).came());
    assert!(hardware.running.get() && hardware.enabled.get());
    hardware.advance(100);
    assert!(!irq.observe().came(), "no periodic rearm");
}

/// The lane is a step of the set-up and of the take-down: no arm writes it.
#[test]
fn the_lane_is_enabled_once_and_no_event_outlives_its_use() {
    let hardware = Hardware::new();
    hardware.timer0_pending.set(true);
    let (mut program, mut irq) = on(&hardware);
    assert!(!irq.observe().came(), "an earlier use's");
    arm(&mut program, micros(1));
    hardware.advance(1);
    assert!(acknowledge(&mut irq).came());
    arm(&mut program, micros(20));
    hardware.advance(20);
    assert!(irq.observe() == Observation::Raised);
    hardware
        .operations
        .borrow_mut()
        .retain(|operation| !matches!(operation, Operation::Observe | Operation::ClearTimer0));
    assert_eq!(
        *hardware.operations.borrow(),
        [
            Operation::Stop,
            Operation::Discard,
            Operation::Enable,
            Operation::Stop,
            Operation::Load(1),
            Operation::Start,
            Operation::Stop,
            Operation::Load(20),
            Operation::Start,
        ]
    );
    hardware.operations.borrow_mut().clear();
    end(&mut program);
    assert_eq!(
        *hardware.operations.borrow(),
        [Operation::Mask, Operation::Stop, Operation::Discard]
    );
    hardware.advance(100);
    let event = irq.observe();
    assert_eq!(event, Observation::Quiet);
}

#[test]
fn a_stop_leaves_the_alarm_that_came_to_the_handler() {
    let hardware = Hardware::new();
    let (mut program, mut irq) = on(&hardware);
    arm(&mut program, micros(1));
    hardware.advance(1);
    program.stop();
    assert!(
        irq.observe() == Observation::Raised,
        "stop is no acknowledgement"
    );
    assert!(acknowledge(&mut irq).came());
    assert!(irq.observe() != Observation::Raised);
}

#[test]
fn irq_acknowledges_timer0_and_preserves_other_pending_causes() {
    let hardware = Hardware::new();
    hardware.timer0_pending.set(true);
    hardware.timer1_pending.set(true);
    hardware.watchdog_pending.set(true);
    let (_, mut irq) = hardware.owners();
    assert!(acknowledge(&mut irq).came());
    assert!(!irq.observe().came());
    assert!(irq.timer1_pending() && irq.watchdog_pending());
}

#[test]
fn program_rearm_cannot_acknowledge_an_existing_irq_cause() {
    let hardware = Hardware::new();
    let (mut program, irq) = on(&hardware);
    hardware.timer0_pending.set(true);
    arm(&mut program, micros(40));
    assert!(irq.observe().came());
}

#[test]
fn an_alarm_shorter_than_its_start_is_delivered() {
    let hardware = Hardware::new();
    hardware.start_elapsed.set(1);
    let (mut program, irq) = on(&hardware);
    arm(&mut program, micros(1));
    assert!(irq.observe() == Observation::Raised && !hardware.armed.get());
}

#[test]
fn spurious_irq_acknowledgement_preserves_a_future_alarm() {
    let hardware = Hardware::new();
    let (mut program, mut irq) = on(&hardware);
    arm(&mut program, micros(40));
    hardware.operations.borrow_mut().clear();
    assert!(!acknowledge(&mut irq).came());
    assert_eq!(*hardware.operations.borrow(), [Operation::Observe]);
    hardware.advance(40);
    assert!(irq.observe() == Observation::Raised);
}

/// Of a crystal of 40 MHz.
const MICROSECONDS: Microseconds = match Microseconds::of(Hertz::constant::<40_000_000>()) {
    Some(microseconds) => microseconds,
    None => panic!("forty cycles a microsecond"),
};

const WORDS: usize = SIZE / size_of::<u32>();

/// The registers' program over `timer`, the enable word over `enables` and the events over
/// `events`: a host block borrows its memory alone.
fn program<'w>(
    timer: &'w mut [u32],
    enables: &'w mut [u32],
    events: &'w mut [u32],
) -> Alarm<oer_portable_machine_mmio::Host<'w>> {
    Alarm {
        timer: Timer0::host(timer).expect("memory fits"),
        enable: InterruptEnable::host(enables).expect("memory fits"),
        events: InterruptEvents::host(events).expect("memory fits"),
        microseconds: MICROSECONDS,
    }
}

#[test]
fn the_registers_have_the_target_the_reload_and_one_lane_while_the_alarm_is_on() {
    for fill in [0, u32::MAX] {
        let (mut words, mut enables, mut events) =
            (vec![fill; WORDS], vec![fill; WORDS], vec![fill; WORDS]);
        let mut program = program(&mut words, &mut enables, &mut events);
        {
            let mut on = program.on();
            on.start(micros(0x1_0000_0011));
            let config = on.0.timer.read_t0config();
            assert_eq!(config.t_en(), t0config::TEn::Enabled);
            assert_eq!(config.t_alarm_en(), t0config::TAlarmEn::Enabled);
            assert_eq!(config.t_increase(), t0config::TIncrease::Increment);
            assert_eq!(config.t_autoreload(), t0config::TAutoreload::Disabled);
            assert_eq!(on.0.timer.read_t0alarmlo().t_alarm_lo(), 17);
            assert_eq!(on.0.timer.read_t0alarmhi().t_alarm_hi().get(), 1);
            assert_eq!(on.0.timer.read_t0loadlo().t_load_lo(), 0);
            assert_eq!(on.0.timer.read_t0loadhi().t_load_hi().get(), 0);
            let enables = on.0.enable.read_int_ena_timers();
            assert_eq!(enables.t0_int_ena(), T0IntEna::Enabled);
            assert!(!enables.t1_int_ena() && !enables.wdt_int_ena());
            on.disarm();
            assert_eq!(on.0.timer.read_t0config().t_en(), t0config::TEn::Disabled);
            let enables = on.0.enable.read_int_ena_timers();
            assert_eq!(enables.t0_int_ena(), T0IntEna::Enabled);
            on.start(micros(5));
        }
        let config = program.timer.read_t0config();
        assert_eq!(config.t_en(), t0config::TEn::Disabled);
        let enables = program.enable.read_int_ena_timers();
        assert_eq!(enables.t0_int_ena(), T0IntEna::Disabled);
        assert!(!enables.t1_int_ena() && !enables.wdt_int_ena());
    }
}

#[test]
fn a_running_alarm_moves_its_target_and_reenables_it_without_a_reload() {
    let (mut words, mut enables, mut events) = (vec![0; WORDS], vec![0; WORDS], vec![0; WORDS]);
    let mut program = program(&mut words, &mut enables, &mut events);
    let mut on = program.on();
    on.0.timer.arm(MICROSECONDS.divider());
    on.0.timer.modify_t0loadlo(|w| {
        w.set_t_load_lo(7);
    });
    on.move_to(micros(0x1_2345_6789));
    assert_eq!(on.0.timer.read_t0alarmlo().t_alarm_lo(), 0x2345_6789);
    assert_eq!(on.0.timer.read_t0alarmhi().t_alarm_hi().get(), 1);
    let config = on.0.timer.read_t0config();
    assert_eq!(config.t_en(), t0config::TEn::Enabled);
    assert_eq!(config.t_alarm_en(), t0config::TAlarmEn::Enabled);
    assert_eq!(config.t_divider(), 40, "the divider stays");
    assert_eq!(
        on.0.timer.read_t0loadlo().t_load_lo(),
        7,
        "nothing is reloaded"
    );
}

#[test]
fn pac_irq_adapter_observes_raw_independently_of_programming() {
    let mut words = vec![u32::MAX; SIZE / size_of::<u32>()];
    let mut irq = AlarmInterrupt(InterruptEvents::host(&mut words).expect("memory fits"));
    let event = irq.acknowledge();
    assert_eq!(event, Observation::Raised);
    // Plain Host memory has no hardware CLR effects. Side-effect behavior,
    // including preservation of sibling causes, is checked by the model above.
    assert!(irq.0.read_int_raw_timers().t1_int_raw());
    assert!(irq.0.read_int_raw_timers().wdt_int_raw());
}

#[test]
fn a_target_is_clamped_into_the_alarm_s_range() {
    let last = Target::LONGEST.as_micros();
    assert_eq!(last, (1 << 54) - 1, "the two alarm words' fields");
    for (delay, count) in [
        (0, 1),
        (40, 40),
        (last, last),
        (last + 1, last),
        (u64::MAX, last),
    ] {
        assert_eq!(micros(delay).count(), count);
    }
    for (from, span, count) in [
        (40, 0, 40),
        (40, 2, 42),
        (last, 1, last),
        (40, u64::MAX, last),
    ] {
        assert_eq!(
            micros(from).later(Duration::from_micros(span)).count(),
            count
        );
    }
}

/// The counter counts microseconds of any clock that has whole ones, and of no other.
#[test]
fn a_microsecond_is_a_whole_number_of_the_clock_s_cycles() {
    let of = |clock| Microseconds::of(clock).map(Microseconds::divider);
    assert_eq!(of(Hertz::constant::<40_000_000>()), crate::Divider::new(40));
    assert_eq!(of(Hertz::constant::<2_000_000>()), crate::Divider::new(2));
    assert_eq!(of(Hertz::constant::<1_000_000>()), None, "no divider");
    assert_eq!(of(Hertz::constant::<32_768>()), None);
    assert_eq!(of(Hertz::constant::<40_500_000>()), None);
}
