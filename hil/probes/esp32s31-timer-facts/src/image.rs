//! The image: a staged boot, the boot hart's thread executor with the
//! console and the HIL agent, and hart 1 started for the concurrent case.
//! Every case runs in the console's command on the boot hart's thread
//! context, its trials with the hart's interrupts masked.

use core::{convert::Infallible, pin::pin};

use core::sync::atomic::{AtomicU32, Ordering};

use oer_hil_services_timer_facts::{
    self as service, ACT_AFTER, AFTER_ALARM_AHEAD, APART_AHEAD, APART_LOW, Apart, Attempt,
    Calibrated, Case, Concurrent, EARLIER_BEFORE_STANDING, LATER_PAST_STANDING, LOOP_STEP, Looped,
    MOST_ATTEMPTS, MOST_TRIALS, Mixed, New, Order, RATE_TICKS, REFERENCE_AHEAD, Ran, Reached,
    Refusal, Request, STANDING_AHEAD, SWEEP_NEW, Shot, Standing, Swept, TOLERANCE, Tally, Timed,
    WINDOW, WordsRead,
};
use oer_portable_machine_riscv::HartCycles;
use oer_portable_memory_placement::Place;
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_contracts_settle::{SettleCounter as _, SettleLimit};
use oer_portable_time_values::Duration;
use oer_portable_values_counter::SignedTicks;
use oer_soc_espressif_esp32s31_composition::console::{Binding, Console};
use oer_soc_espressif_esp32s31_composition::{
    Esp32s31,
    platform::Entropy,
    second,
    secondary::OnHart1,
    start::{self, Chip, Hart0Tasks, Last, StartFault, Timer},
};
use oer_soc_espressif_esp32s31_hal::peripherals::software_interrupt::{FromCpu0Irq, FromCpu1Irq};
use oer_soc_espressif_esp32s31_hal::peripherals::system_timer::{
    SystimerAlarm0, SystimerAlarm1, SystimerAlarm2,
};
use oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::ConsoleInterrupt;
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;
use oer_soc_espressif_family_contracts_platform::AlarmPart as _;
use oer_soc_espressif_family_interrupt_table::Leaves;
use oer_soc_espressif_family_platform_executor::Root;

use crate::comparators::{Counter, One, Two};
use crate::trial::{Cycle, Cycles, Rate, Seen, before, classify, expected, narrow};

oer_soc_espressif_family_platform_runtime::interrupt_table! {
    byte: [oer_soc_espressif_esp32s31_hal::system::platform::LineEnable];
    contexts { app: 1; }
    wake: WakeToken = FromCpu0Irq => oer_soc_espressif_family_platform_executor::wake_handler::<Esp32s31, 0, FromCpu0Irq>, line 40, context app, hart 0, Hardware;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::image::on_usb, line 41, context app, hart 0, Hardware;
    alarm: AppAlarm = SystimerAlarm0 => oer_soc_espressif_family_platform_executor::alarm_interrupt::<Hart0Tasks, 0, SystimerAlarm0>, line 42, context app, hart 0, Hardware;
    /// Hart 1's own.
    wake1: Wake1Token = FromCpu1Irq => oer_soc_espressif_family_platform_executor::wake_handler::<Esp32s31, 1, FromCpu1Irq>, line 40, context app, hart 1, Rest;
}

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// The console, whose interrupt raises its endpoint's signal.
    static CONSOLE: Binding = Binding::new::<ConsoleUsb, WakeToken>(), in critical_data "console_usb";
}

/// The console's handler.
fn on_usb(part: &mut ConsoleInterrupt) -> Leaves {
    CONSOLE.interrupt(part)
}

oer_soc_espressif_esp32s31_composition::entry!(main);
second!(Second: Hart1Parts => second, table InterruptTable);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

/// The bound of one alarm's wait: 1 ms, far above every target's distance.
const ALARM_BOUND_MICROS: u32 = 1_000;
/// The bound of the boot's rate measurement: 20 ms, twice its span.
const RATE_BOUND_MICROS: u32 = 20_000;
/// Hart 1's answer to a stop: 20 waits of 1 ms, far above one bounded poll.
const HART1_ANSWER_WAITS: u32 = 20;

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// The boot hart's latest request to hart 1: odd runs its loop, the next
    /// even number stops it. Written by the boot hart.
    static REQUEST: AtomicU32 = AtomicU32::new(0), in critical_data "hart_exchange";
    /// The first target of hart 1's loop, low and high word, published
    /// before an odd request. Written by the boot hart.
    static BASE: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)], in critical_data "hart_exchange";
    /// Hart 1's counts of its last loop: loads, alarms, missed. Written by
    /// hart 1 before `DONE`.
    static COUNTS: [AtomicU32; 3] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)], in critical_data "hart_exchange";
    /// The stop request hart 1 answered last. Written by hart 1.
    static DONE: AtomicU32 = AtomicU32::new(0), in critical_data "hart_exchange";
}

/// What hart 1 is lent for its one run: comparator 2, its alarm part and the
/// cycle counter with the cycles of one microsecond.
struct Hart1Parts {
    two: Two,
    alarm: SystimerAlarm2,
    cycles: CycleCounter,
    per_micro: Cycles,
}

/// One microsecond, by which the hart's cycles are counted.
const MICROSECOND: SettleLimit = SettleLimit::constant::<1>();

/// Bring the probe up and run it for good.
fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let (chip, irq, mut hart, hart1) = chip.adopt_both::<Second>(InterruptTable)?;
    let Interrupts {
        alarm,
        console_usb,
        wake,
    } = irq;
    let timer = chip.system_timer;
    let time = hart.start_timer(timer.counter, timer.comparators, alarm, timer.alarm0)?;
    // After the executor's bind of comparator 0 and before its first
    // program: the enables are written here, once.
    let (one, two, ticks) = crate::comparators::claim();
    let per_micro = chip.cycles.cycles(MICROSECOND);
    let mut bench = Bench {
        one,
        alarm: timer.alarm1,
        ticks,
        cycles: chip.cycles,
        per_micro,
    };
    let rate = bench.calibrate();
    let boot = oer_hil_agent::boot_identity(&mut Entropy::new(chip.entropy, chip.cycles))?;
    // The pads stay held by this frame, which lives as long as the program.
    let (console, _pads) = CONSOLE.open(&hart.on_hart(), hart.router(), console_usb)?;
    let (writer, _rights) = chip.rights.next();
    // The run does not end: hart 1 loops for the program's life.
    let _running = hart1.run(Hart1Parts {
        two,
        alarm: timer.alarm2,
        cycles: chip.cycles,
        per_micro,
    });
    let mut host = Host {
        console,
        boot,
        last,
        writer: WRITER.take(writer),
        observing: Observing,
        commanding: Owner {
            bench,
            rate,
            hart1: Hart1::Idle { last: 0 },
            timer: time.timer(),
        },
    };
    let host = pin!(serve(&mut host));
    let lines = chip.software_interrupts;
    hart.run(
        &time,
        chip.watchdogs.rtc,
        lines.line0,
        wake,
        lines.irq0,
        Root::new(host),
    )
}

// ---------------------------------------------------------------- bench

/// Comparator 1 and what its trials need, on the boot hart.
struct Bench {
    one: One,
    alarm: SystimerAlarm1,
    ticks: Counter,
    cycles: CycleCounter,
    per_micro: Cycles,
}

/// A trial's reference: its target and the cycle its alarm was seen at.
#[derive(Clone, Copy)]
struct Reference {
    target: u64,
    seen: Cycle,
}

/// What one trial of a [`Run`](service::Run) saw: the alarms before its
/// strobe, the strobe's cycle, the alarms after it and the cycle its alarm
/// is expected at.
struct Observed {
    before: Seen,
    after: Seen,
    expected: Cycle,
}

/// The cycles before an act within which its wait stops polling the
/// comparator and spins on the cycle counter alone, so that the strobe
/// falls on its cycle.
const SPIN: SignedTicks<HartCycles> = SignedTicks::new(-64);

/// One high word of the counter, in ticks.
const HIGH_WORD: u64 = 1 << 32;

impl Bench {
    fn sample(&self) -> Cycle {
        self.cycles.sample()
    }

    /// The cycle `micros` after `from`.
    fn after_micros(&self, from: Cycle, micros: u32) -> Cycle {
        from.after(self.per_micro.saturating_mul(micros))
    }

    /// Comparator 1's alarms until `until`, each acknowledged when seen;
    /// each round polls `INT_RAW` first, then the cycle counter.
    fn watch(&mut self, until: Cycle, mut seen: Seen) -> Seen {
        loop {
            let raised = self.one.raised();
            let now = self.sample();
            if raised {
                seen = seen.with(now);
                self.alarm.acknowledge();
            }
            if !before(now, until) {
                return seen;
            }
        }
    }

    /// The first alarm before `until`, acknowledged: its cycle.
    fn first(&mut self, until: Cycle) -> Option<Cycle> {
        loop {
            let raised = self.one.raised();
            let now = self.sample();
            if raised {
                self.alarm.acknowledge();
                return Some(now);
            }
            if !before(now, until) {
                return None;
            }
        }
    }

    /// The strobe at cycle `at`: the alarms until shortly before it, then
    /// a spin on the cycle counter alone; the strobe's cycle.
    fn strobe_at(&mut self, at: Cycle, seen: Seen) -> (Seen, Cycle) {
        let seen = self.watch(at.offset(SPIN), seen);
        while before(self.sample(), at) {}
        let strobe = self.sample();
        self.one.strobe();
        (seen, strobe)
    }

    /// A target `ahead` of the counter loaded once the previous alarm was
    /// acknowledged, and its alarm: the trial's reference. `None` when the
    /// counter did not verify, the target could not be written or the
    /// alarm did not come within its bound.
    fn reference(&mut self, ahead: u64) -> Option<Reference> {
        let now = self.ticks.now().ok()?;
        let target = now.wrapping_add(ahead);
        self.one.load(target).ok()?;
        // The target lies ahead: what is acknowledged here is an earlier
        // target's.
        self.alarm.acknowledge();
        let bound = self.after_micros(self.sample(), ALARM_BOUND_MICROS);
        let seen = self.first(bound)?;
        Some(Reference { target, seen })
    }

    /// The boot's rate: two alarms [`RATE_TICKS`] apart.
    fn calibrate(&mut self) -> Calibrated {
        let Some(start) = self.reference(REFERENCE_AHEAD) else {
            return Calibrated::Missed;
        };
        if self
            .one
            .load(start.target.wrapping_add(RATE_TICKS))
            .is_err()
        {
            return Calibrated::Missed;
        }
        let bound = self.after_micros(start.seen, RATE_BOUND_MICROS);
        match (self.first(bound), u32::try_from(RATE_TICKS)) {
            (Some(end), Ok(ticks)) => Calibrated::Rate {
                ticks,
                cycles: end.since(start.seen).count(),
            },
            _ => Calibrated::Missed,
        }
    }

    /// The standing target `over` names: loaded when it is ahead, the
    /// reference's left when it is reached.
    fn stand(&mut self, reference: Reference, over: Standing) -> Option<()> {
        match over {
            Standing::Reached => Some(()),
            Standing::Ahead => self
                .one
                .load(reference.target.wrapping_add(STANDING_AHEAD))
                .ok(),
        }
    }

    /// One trial of `case`; `None` when it could not act (see
    /// [`Self::reference`]).
    fn trial(&mut self, case: Case, rate: Rate) -> Option<Observed> {
        let reference = self.reference(REFERENCE_AHEAD)?;
        let r = reference.target;
        let at = |ticks| expected(rate, reference.seen, ticks);
        let act = at(ACT_AFTER);
        // The ticks after the reference the alarm is expected at: `None`
        // for an alarm expected at the strobe.
        let (before_strobe, strobe, ahead) = match case {
            Case::Later | Case::Earlier => {
                let new = match case {
                    Case::Later => STANDING_AHEAD.saturating_add(LATER_PAST_STANDING),
                    _ => STANDING_AHEAD.saturating_sub(EARLIER_BEFORE_STANDING),
                };
                self.stand(reference, Standing::Ahead)?;
                self.one.prepare(r.wrapping_add(new)).ok()?;
                let (seen, strobe) = self.strobe_at(act, Seen::NONE);
                (seen, strobe, Some(new))
            }
            Case::AfterAlarm => {
                let new = ACT_AFTER.saturating_add(AFTER_ALARM_AHEAD);
                self.one.prepare(r.wrapping_add(new)).ok()?;
                let (seen, strobe) = self.strobe_at(act, Seen::NONE);
                (seen, strobe, Some(new))
            }
            Case::Behind { ticks, over } => {
                self.stand(reference, over)?;
                // At the strobe the counter is the act's.
                let target = r.wrapping_add(ACT_AFTER).wrapping_sub(u64::from(ticks));
                self.one.prepare(target).ok()?;
                let (seen, strobe) = self.strobe_at(act, Seen::NONE);
                (seen, strobe, None)
            }
            Case::Apart(Apart { mixed, order }) => {
                let new = ACT_AFTER.saturating_add(APART_AHEAD);
                let target = r.wrapping_add(new);
                // The standing target one high word ahead: its low word
                // behind the counter's at the act, or past the new target's.
                let low = match mixed {
                    Mixed::Passed => r.wrapping_add(ACT_AFTER).wrapping_sub(APART_LOW),
                    Mixed::Ahead => target.wrapping_add(APART_LOW),
                };
                self.one.load(low.wrapping_add(HIGH_WORD)).ok()?;
                let (seen, strobe) = match order {
                    Order::Early => {
                        self.one.prepare(target).ok()?;
                        self.strobe_at(act, Seen::NONE)
                    }
                    Order::HighFirst | Order::LowFirst => {
                        let seen = self.watch(act, Seen::NONE);
                        if let Order::HighFirst = order {
                            self.one.write_high(target).ok()?;
                            self.one.write_low(target).ok()?;
                        } else {
                            self.one.write_low(target).ok()?;
                            self.one.write_high(target).ok()?;
                        }
                        let strobe = self.sample();
                        self.one.strobe();
                        (seen, strobe)
                    }
                };
                (seen, strobe, Some(new))
            }
        };
        let (until, expected) = match ahead {
            Some(new) => (at(new.saturating_add(WINDOW)), at(new)),
            None => (strobe.after(narrow(rate.cycles_of(WINDOW))), strobe),
        };
        let after = self.watch(until, Seen::NONE);
        Some(Observed {
            before: before_strobe,
            after,
            expected,
        })
    }

    /// One trial of case d′: the standing target, and the new one strobed
    /// `asked` cycles from the standing target's expected cycle.
    fn attempt(&mut self, asked: SignedTicks<HartCycles>, new: New, rate: Rate) -> Attempt {
        self.attempted(asked, new, rate).unwrap_or(Attempt::Lost)
    }

    fn attempted(
        &mut self,
        asked: SignedTicks<HartCycles>,
        new: New,
        rate: Rate,
    ) -> Option<Attempt> {
        let reference = self.reference(REFERENCE_AHEAD)?;
        let standing = reference.target.wrapping_add(STANDING_AHEAD);
        let expiry = expected(rate, reference.seen, STANDING_AHEAD);
        self.one.load(standing).ok()?;
        let target = match new {
            New::Future => standing.wrapping_add(SWEEP_NEW),
            New::Behind => standing.wrapping_sub(SWEEP_NEW),
        };
        self.one.prepare(target).ok()?;
        let (seen, strobe) = self.strobe_at(expiry.offset(asked), Seen::NONE);
        let until = expected(
            rate,
            reference.seen,
            STANDING_AHEAD
                .saturating_add(SWEEP_NEW)
                .saturating_add(WINDOW),
        );
        let seen = self.watch(until, seen);
        Some(Attempt::Made {
            strobe: strobe.from(expiry).count(),
            alarms: seen.count,
            first: seen.first.map(|cycle| cycle.from(expiry).count()),
            second: seen.second.map(|cycle| cycle.from(expiry).count()),
        })
    }

    /// One trial of case h: over `over`, a target `quarters` quarter ticks
    /// ahead of the counter at the strobe; one read of the counter after
    /// the strobe, then the watch.
    fn shot(&mut self, quarters: i16, over: Standing, rate: Rate) -> Timed {
        self.shoot(quarters, over, rate).unwrap_or(Timed::Lost)
    }

    fn shoot(&mut self, quarters: i16, over: Standing, rate: Rate) -> Option<Timed> {
        let reference = self.reference(REFERENCE_AHEAD)?;
        self.stand(reference, over)?;
        let target = reference.target.wrapping_add(ACT_AFTER);
        let expected = expected(rate, reference.seen, ACT_AFTER);
        self.one.prepare(target).ok()?;
        // Ahead by `quarters` at the strobe: the strobe that much before
        // the target's cycle.
        let lead = narrow(rate.cycles_of_quarters(quarters.unsigned_abs()))
            .count()
            .cast_signed();
        let at = expected.offset(SignedTicks::new(if quarters >= 0 {
            lead.wrapping_neg()
        } else {
            lead
        }));
        let (_, strobe) = self.strobe_at(at, Seen::NONE);
        let read = self.ticks.now().ok()?;
        let seen = self.watch(strobe.after(narrow(rate.cycles_of(WINDOW))), Seen::NONE);
        Some(Timed::Made {
            strobe: strobe.from(expected).count(),
            read: i32::try_from(read.wrapping_sub(target).cast_signed()).unwrap_or(i32::MAX),
            alarms: seen.count,
            first: seen.first.map(|cycle| cycle.since(strobe).count()),
        })
    }

    /// Case g′: over a target still ahead, a target `ahead` of the counter.
    fn far(&mut self, ahead: u64, rate: Rate) -> Reached {
        let Ok(now) = self.ticks.now() else {
            return Reached::Refused(Refusal::Unverified);
        };
        // The standing target ahead past the window: it cannot fire in it.
        if self
            .one
            .load(now.wrapping_add(WINDOW.saturating_mul(2)))
            .is_err()
            || self.one.prepare(now.wrapping_add(ahead)).is_err()
        {
            return Reached::Refused(Refusal::Unverified);
        }
        // Whatever an earlier target raised is acknowledged before the
        // strobe: an alarm at once must stay seen.
        self.alarm.acknowledge();
        let strobe = self.sample();
        self.one.strobe();
        match self.first(strobe.after(narrow(rate.cycles_of(WINDOW)))) {
            Some(cycle) => Reached::AtOnce {
                latency: cycle.since(strobe).count(),
            },
            None => Reached::Waiting,
        }
    }
}

// ---------------------------------------------------------------- hart 1

/// Hart 1's loop on the boot hart's requests: each odd request runs it
/// from the published base until the next request, then publishes its
/// counts and the request it answered.
/// It takes no interrupt: they stay masked, as a run begins.
fn second(_: &mut OnHart1<'_, Second>, parts: Hart1Parts) -> Hart1Parts {
    follow(parts)
}

/// Run the loop as often as it is asked for.
fn follow(parts: Hart1Parts) -> ! {
    let Hart1Parts {
        mut two,
        mut alarm,
        cycles,
        per_micro,
    } = parts;
    let bound = per_micro.saturating_mul(ALARM_BOUND_MICROS);
    let mut answered = 0;
    loop {
        let request = REQUEST.load(Ordering::Acquire);
        if request == answered || request.is_multiple_of(2) {
            continue;
        }
        let mut target = u64::from(BASE[0].load(Ordering::Acquire))
            | u64::from(BASE[1].load(Ordering::Acquire)) << 32;
        let (mut loads, mut alarms, mut missed) = (0_u32, 0_u32, 0_u32);
        while REQUEST.load(Ordering::Acquire) == request {
            // Acknowledged before the load: an alarm at once stays seen.
            alarm.acknowledge();
            loads = loads.wrapping_add(1);
            let written = two.load(target);
            target = target.wrapping_add(LOOP_STEP);
            // A target is taken modulo the counter's range: its write cannot
            // fail, and would count as missed.
            if written.is_err() {
                missed = missed.wrapping_add(1);
                continue;
            }
            let start = cycles.sample();
            loop {
                if two.raised() {
                    alarms = alarms.wrapping_add(1);
                    break;
                }
                if cycles.sample().since(start) >= bound {
                    missed = missed.wrapping_add(1);
                    break;
                }
            }
        }
        for (count, value) in COUNTS.iter().zip([loads, alarms, missed]) {
            count.store(value, Ordering::Relaxed);
        }
        answered = request.wrapping_add(1);
        DONE.store(answered, Ordering::Release);
    }
}

/// Hart 1's loop, as the boot hart's owner knows it.
#[derive(Clone, Copy)]
enum Hart1 {
    /// No loop runs; `last` is the request hart 1 answered last.
    Idle {
        last: u32,
    },
    Running {
        request: u32,
    },
}

// ---------------------------------------------------------------- host

oer_protocols_hil_agent::image_keys! {
    /// The probe: the base module and the timer facts' requests.
    KEYS = [Request]
}

const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image {
    keys: KEYS,
    well: oer_hil_agent::SaysWell::Agent,
};

/// The console's state: only the console's task touches it.
static WRITER: Place<start::First, oer_hil_agent::Writer> =
    Place::new(oer_hil_agent::Writer::new());

/// What the console answers at once: nothing; every request is a command.
struct Observing;

impl service::Observer for Observing {}

/// The comparators' owner on the boot hart: the bench, the boot's rate and
/// hart 1's loop.
struct Owner<'t> {
    bench: Bench,
    rate: Calibrated,
    hart1: Hart1,
    timer: Timer<'t>,
}

impl Owner<'_> {
    /// The boot's rate, measured again when its measurement missed an alarm: with the
    /// hart's interrupts masked, as at the boot, for at most its bound of 20 ms.
    fn rate(&mut self) -> Option<Rate> {
        if let Calibrated::Missed = self.rate {
            self.rate = oer_portable_machine_riscv::interrupt_free(|| self.bench.calibrate());
        }
        match self.rate {
            Calibrated::Rate { ticks, cycles } => Some(Rate::new(ticks, Cycles::new(cycles))),
            Calibrated::Missed => None,
        }
    }
}

impl service::Commander for Owner<'_> {
    async fn calibrate(&mut self, _request: service::Calibrate) -> Calibrated {
        self.rate
    }

    async fn run(&mut self, request: service::Run) -> Ran {
        let Some(rate) = self.rate() else {
            return Ran::Refused(Refusal::NoRate);
        };
        if request.trials == 0 || request.trials > MOST_TRIALS {
            return Ran::Refused(Refusal::Trials);
        }
        let mut tally = Tally::EMPTY;
        let tolerance = narrow(rate.cycles_of(TOLERANCE));
        for _ in 0..request.trials {
            let observed =
                oer_portable_machine_riscv::interrupt_free(|| self.bench.trial(request.case, rate));
            tally.trials = tally.trials.saturating_add(1);
            let Some(observed) = observed else {
                tally.lost = tally.lost.saturating_add(1);
                continue;
            };
            if observed.before.count > 0 {
                tally.before_strobe = tally.before_strobe.saturating_add(1);
            }
            if let Some(bin) = tally.after_strobe.get_mut(observed.after.bin()) {
                *bin = bin.saturating_add(1);
            }
            if let Some(first) = observed.after.first {
                tally.first = tally.first.with(first.from(observed.expected));
            }
            let (early, on_time) = classify(observed.after, observed.expected, tolerance);
            if early {
                tally.early = tally.early.saturating_add(1);
            }
            if let Some(deviation) = on_time {
                tally.on_time = tally.on_time.saturating_add(1);
                tally.at = tally.at.with(deviation);
            }
        }
        Ran::Done(tally)
    }

    async fn sweep(&mut self, request: service::Sweep) -> Swept {
        let Some(rate) = self.rate() else {
            return Swept::Refused(Refusal::NoRate);
        };
        if request.trials == 0 || usize::from(request.trials) > MOST_ATTEMPTS {
            return Swept::Refused(Refusal::Trials);
        }
        let mut attempts = heapless::Vec::new();
        for _ in 0..request.trials {
            let attempt = oer_portable_machine_riscv::interrupt_free(|| {
                self.bench
                    .attempt(SignedTicks::new(request.offset), request.new, rate)
            });
            // At most `MOST_ATTEMPTS` trials: the list has room for each.
            if attempts.push(attempt).is_err() {
                break;
            }
        }
        Swept::Done(attempts)
    }

    async fn short(&mut self, request: service::Short) -> Shot {
        let Some(rate) = self.rate() else {
            return Shot::Refused(Refusal::NoRate);
        };
        if request.trials == 0 || usize::from(request.trials) > MOST_ATTEMPTS {
            return Shot::Refused(Refusal::Trials);
        }
        let mut shots = heapless::Vec::new();
        for _ in 0..request.trials {
            let shot = oer_portable_machine_riscv::interrupt_free(|| {
                self.bench.shot(request.quarters, request.over, rate)
            });
            // At most `MOST_ATTEMPTS` trials: the list has room for each.
            if shots.push(shot).is_err() {
                break;
            }
        }
        Shot::Done(shots)
    }

    async fn far(&mut self, request: service::Far) -> Reached {
        let Some(rate) = self.rate() else {
            return Reached::Refused(Refusal::NoRate);
        };
        oer_portable_machine_riscv::interrupt_free(|| self.bench.far(request.ahead, rate))
    }

    async fn concurrent(&mut self, request: Concurrent) -> Looped {
        match (request, self.hart1) {
            (Concurrent::Start, Hart1::Idle { last }) => {
                let Ok(now) = self.bench.ticks.now() else {
                    return Looped::Refused(Refusal::Hart1Silent);
                };
                let [low, high]: [u32; 2] = bytemuck::cast(now.wrapping_add(STANDING_AHEAD));
                BASE[0].store(low, Ordering::Relaxed);
                BASE[1].store(high, Ordering::Relaxed);
                let request = last.wrapping_add(1);
                REQUEST.store(request, Ordering::Release);
                self.hart1 = Hart1::Running { request };
                Looped::Started
            }
            (Concurrent::Start, Hart1::Running { .. }) => Looped::Refused(Refusal::Running),
            (Concurrent::Stop, Hart1::Idle { .. }) => Looped::Refused(Refusal::NotRunning),
            (Concurrent::Stop, Hart1::Running { request }) => {
                let stop = request.wrapping_add(1);
                REQUEST.store(stop, Ordering::Release);
                for _ in 0..HART1_ANSWER_WAITS {
                    if DONE.load(Ordering::Acquire) == stop {
                        self.hart1 = Hart1::Idle { last: stop };
                        let [loads, alarms, missed] =
                            COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed));
                        return Looped::Stopped {
                            loads,
                            alarms,
                            missed,
                        };
                    }
                    let next = self.timer.now().saturating_add(Duration::from_millis(1));
                    self.timer.wait_until(next).await;
                }
                Looped::Refused(Refusal::Hart1Silent)
            }
        }
    }

    async fn words(&mut self, _request: service::Words) -> WordsRead {
        let (work, interrupt) = self.bench.one.enables();
        WordsRead { work, interrupt }
    }
}

/// What the host's link takes at boot.
struct Host<'t> {
    console: Console,
    boot: u64,
    last: Last,
    writer: &'static mut oer_hil_agent::Writer,
    observing: Observing,
    commanding: Owner<'t>,
}

/// The application level's task: the HIL console, which runs each command
/// on the comparators' owner.
async fn serve(host: &mut Host<'_>) {
    oer_hil_agent::serve::<Request, _, _>(
        &mut host.console,
        host.boot,
        &host.last,
        IMAGE,
        oer_hil_agent::Mount {
            writer: host.writer,
            observer: &mut host.observing,
            commander: &mut host.commanding,
        },
    )
    .await
}
