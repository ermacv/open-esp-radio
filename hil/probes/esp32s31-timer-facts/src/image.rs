//! The image: a staged boot, the boot hart's thread executor with the
//! console and the HIL agent, and hart 1 started for the concurrent case.
//! Every case runs in the console's command on the boot hart's thread
//! context, its trials with the hart's interrupts masked.

use core::convert::Infallible;

use core::sync::atomic::{AtomicU32, Ordering};

use oer_hil_services_timer_facts::{
    self as service, ACT_AFTER, AFTER_ALARM_AHEAD, APART_AHEAD, APART_LOW, Apart, Attempt,
    Calibrated, Case, Concurrent, EARLIER_BEFORE_STANDING, LATER_PAST_STANDING, LOOP_STEP, Looped,
    MOST_ATTEMPTS, MOST_TRIALS, Mixed, New, Order, RATE_SPAN, REFERENCE_AHEAD, Ran, Reached,
    Refusal, Request, STANDING_AHEAD, SWEEP_NEW, Shot, Span, Standing, Swept, TOLERANCE, Tally,
    Timed, WINDOW, WordsRead,
};
use oer_ip_espressif_systimer_access_order::{
    AlarmPart as _, AlarmTarget as _, Count, Counts, Unverified, read,
};
use oer_portable_machine_riscv::HartCycles;
use oer_portable_machine_riscv::OnHart;
use oer_portable_memory_placement::{Place, pinned};
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_contracts_settle::{SettleCounter as _, SettleLimit};
use oer_portable_time_values::Duration;
use oer_portable_values_counter::{SignedTicks, Ticks};
use oer_soc_espressif_esp32s31_composition::console::{Binding, Device};
use oer_soc_espressif_esp32s31_composition::level_alarm::Timg0LevelAlarm;
use oer_soc_espressif_esp32s31_composition::{
    platform::Entropy,
    second,
    secondary::{OnHart1, Wake1},
    start::{self, Alarm0, Chip, Last, StartFault, SystemClock, Time, Timer, Wake0},
};
use oer_soc_espressif_esp32s31_hal::peripherals::system_timer::{
    Alarm, Enables, SystimerAlarm0, SystimerAlarm1, SystimerAlarm2, SystimerTarget1,
};
use oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::ConsoleInterrupt;
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;
use oer_soc_espressif_family_interrupt_table::{Leaves, TaskPart};
use oer_soc_espressif_family_platform_executor::{Root, Waits, level};

use crate::level::{AlarmPart, LevelPend};
use crate::trial::{Cycle, Cycles, Rate, Seen, before, classify, distance, expected};

oer_soc_espressif_family_platform_runtime::interrupt_table! {
    byte: [oer_soc_espressif_esp32s31_hal::system::platform::LineEnable];
    contexts { app: 1; level: 2; level_alarm: 3; }
    wake: WakeToken = Wake0 => Wake0::enter, line 40, context app, hart 0, Hardware;
    level: LevelTask = TaskPart => crate::level::Level, line 17, context level, hart 0, Task;
    level_alarm: LevelAlarm = crate::level::AlarmPart => crate::level::alarmed, with here, line 18, context level_alarm, hart 0, Hardware;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::image::on_usb, line 41, context app, hart 0, Hardware;
    alarm: AppAlarm = Alarm0<SystimerAlarm0> => Alarm0::enter, line 42, context app, hart 0, Hardware;
    /// Hart 1's own.
    wake1: Wake1Token = Wake1 => Wake1::enter, line 40, context app, hart 1, Rest;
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

/// The bound of one alarm's wait, far above every target's distance.
const ALARM_BOUND: Duration = Duration::from_millis(1);
/// The bound of the boot's rate measurement: twice its span.
const RATE_BOUND: Duration = Duration::from_millis(20);
/// How long hart 1 is waited for after a stop, far above one bounded poll, and how often it
/// is looked for meanwhile.
const HART1_ANSWER: Duration = Duration::from_millis(20);
const HART1_LOOK: Duration = Duration::from_millis(1);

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

/// What hart 1 is lent for its one run: comparator 2 and the
/// cycle counter with the cycles of one microsecond.
struct Hart1Parts {
    two: Alarm<SystimerAlarm2>,
    cycles: CycleCounter,
    per_micro: Cycles,
}

/// One microsecond, by which the hart's cycles are counted.
const MICROSECOND: SettleLimit = SettleLimit::constant::<1>();

/// Bring the probe up and run it for good.
fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let (chip, irq, hart, hart1) = chip.adopt_both::<Second>(InterruptTable)?;
    let Interrupts {
        alarm,
        console_usb,
        level: level_task,
        level_alarm,
        wake,
    } = irq;
    let time = Time::start(chip.system_timer)?;
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, alarm, time.alarm0);
    let per_micro = chip.cycles.cycles(MICROSECOND);
    let mut bench = Bench {
        one: time.alarm1.target,
        alarm: time.alarm1.interrupt,
        clock: time.clock,
        enables: time.enables,
        cycles: chip.cycles,
        per_micro,
    };
    let rate = bench.calibrate();
    let boot = oer_hil_agent::boot_identity(&mut Entropy::new(chip.entropy, chip.cycles))?;
    let (_clocks, shares) = chip.clocks.running();
    let console = CONSOLE.device(hart.router(), chip.console, console_usb, shares.console);
    let (writer, rights) = chip.rights.next();
    let (line, bound) = level::bind::<crate::level::Level, _, 0, _>(hart.router(), level_task);
    let pend = || LevelPend::of_task(&bound, chip.pend_lines.line::<17>());
    let timg0 = chip.timg0_alarm.take();
    let alarm = hart.router().bind(
        level_alarm,
        AlarmPart {
            part: timg0.interrupt,
            pend: pend(),
        },
    );
    let parts = crate::level::Parts {
        line,
        alarm: Timg0LevelAlarm::new(timg0.alarm, alarm),
        told: pend(),
        clock: time.clock,
        cycles: chip.cycles,
    };
    // The run does not end: hart 1 loops for the program's life.
    let _running = hart1.run(Hart1Parts {
        two: time.alarm2,
        cycles: chip.cycles,
        per_micro,
    });
    let (owner, level) = crate::level::owned(rights, parts, hart.on_hart(), own.timer());
    pinned!(level_runs = async { owner.run().await });
    let mut host = Host {
        console,
        hart: hart.on_hart(),
        timer: own.timer(),
        boot,
        last,
        writer: WRITER.take(writer),
        observing: Observing,
        commanding: Owner {
            bench,
            rate,
            hart1: Hart1::Idle { last: 0 },
            level,
            timer: own.timer(),
        },
    };
    pinned!(host = serve(&mut host));
    let lines = chip.software_interrupts;
    hart.run(
        own,
        chip.watchdogs.rtc,
        lines.line0,
        wake,
        lines.irq0,
        (Root::new(host), Root::new(level_runs)),
    )
}

// ---------------------------------------------------------------- bench

/// Comparator 1 and what its trials need, on the boot hart.
struct Bench {
    one: SystimerTarget1,
    alarm: SystimerAlarm1,
    clock: SystemClock,
    enables: Enables,
    cycles: CycleCounter,
    per_micro: Cycles,
}

/// A trial's reference: its target and the cycle its alarm was seen at.
#[derive(Clone, Copy)]
struct Reference {
    target: Count,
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

/// One high word of the counter.
const HIGH_WORD: Counts = Counts::new(1 << 32);

/// `span` of the service's dictionary as the driver counts it: one counter, whose two names
/// meet here alone.
const fn counts(span: Span) -> Counts {
    Counts::new(span.count())
}

/// `span` before `at`.
const fn earlier(at: Count, span: Span) -> Count {
    Count::new(at.count().wrapping_sub(span.count()))
}

impl Bench {
    /// The counter, read whole.
    fn now(&self) -> Result<Count, Unverified> {
        read(self.clock.latch())
    }

    /// `target`'s two words, high first, with no load.
    fn prepare(&mut self, target: Count) {
        self.one.write_high(target);
        self.one.write_low(target);
    }

    /// `target` whole, loaded.
    fn load(&mut self, target: Count) {
        self.one.load(target);
    }

    fn sample(&self) -> Cycle {
        self.cycles.sample()
    }

    /// The cycle `span` after `from`.
    fn after(&self, from: Cycle, span: Duration) -> Cycle {
        from.after(self.per_micro.saturating_mul(span.record_micros()))
    }

    /// Comparator 1's alarms until `until`, each acknowledged when seen;
    /// each round polls `INT_RAW` first, then the cycle counter.
    fn watch(&mut self, until: Cycle, mut seen: Seen) -> Seen {
        loop {
            let raised = self.alarm.raised();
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
            let raised = self.alarm.raised();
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
    /// counter did not verify or the alarm did not come within its bound.
    fn reference(&mut self, ahead: Span) -> Option<Reference> {
        let now = self.now().ok()?;
        let target = now.after(counts(ahead));
        self.load(target);
        // The target lies ahead: what is acknowledged here is an earlier
        // target's.
        self.alarm.acknowledge();
        let bound = self.after(self.sample(), ALARM_BOUND);
        // Over a standing target of a greater high word, the one that the timer's start leaves
        // or a far one of case g′, a load may raise at its strobe, long before the target: such
        // an alarm is no reference.
        // SOURCE(esp32s31): `HW33_S31_SYSTIMER_LOAD_20261123`.
        loop {
            let seen = self.first(bound)?;
            if self.now().ok()?.count() >= target.count() {
                return Some(Reference { target, seen });
            }
        }
    }

    /// The boot's rate: two alarms [`RATE_SPAN`] apart.
    fn calibrate(&mut self) -> Calibrated {
        let Some(start) = self.reference(REFERENCE_AHEAD) else {
            return Calibrated::Missed;
        };
        self.load(start.target.after(Counts::new(RATE_SPAN.wide().count())));
        let bound = self.after(start.seen, RATE_BOUND);
        match self.first(bound) {
            Some(end) => Calibrated::Rate {
                ticks: RATE_SPAN.count(),
                cycles: end.since(start.seen).count(),
            },
            None => Calibrated::Missed,
        }
    }

    /// The standing target `over` names: loaded when it is ahead, the
    /// reference's left when it is reached.
    fn stand(&mut self, reference: Reference, over: Standing) {
        match over {
            Standing::Reached => {}
            Standing::Ahead => self.load(reference.target.after(counts(STANDING_AHEAD))),
        }
    }

    /// One trial of `case`; `None` when it could not act (see
    /// [`Self::reference`]).
    fn trial(&mut self, case: Case, rate: Rate) -> Option<Observed> {
        let reference = self.reference(REFERENCE_AHEAD)?;
        let r = reference.target;
        let at = |span| expected(rate, reference.seen, span);
        let act = at(ACT_AFTER)?;
        // The span after the reference the alarm is expected at: `None`
        // for an alarm expected at the strobe.
        let (before_strobe, strobe, ahead) = match case {
            Case::Later | Case::Earlier => {
                let new = match case {
                    Case::Later => STANDING_AHEAD.saturating_add(LATER_PAST_STANDING),
                    _ => STANDING_AHEAD.saturating_sub(EARLIER_BEFORE_STANDING),
                };
                self.stand(reference, Standing::Ahead);
                self.prepare(r.after(counts(new)));
                let (seen, strobe) = self.strobe_at(act, Seen::NONE);
                (seen, strobe, Some(new))
            }
            Case::AfterAlarm => {
                let new = ACT_AFTER.saturating_add(AFTER_ALARM_AHEAD);
                self.prepare(r.after(counts(new)));
                let (seen, strobe) = self.strobe_at(act, Seen::NONE);
                (seen, strobe, Some(new))
            }
            Case::Behind { ticks, over } => {
                self.stand(reference, over);
                // At the strobe the counter is the act's.
                let target = earlier(r.after(counts(ACT_AFTER)), Span::new(u64::from(ticks)));
                self.prepare(target);
                let (seen, strobe) = self.strobe_at(act, Seen::NONE);
                (seen, strobe, None)
            }
            Case::Apart(Apart { mixed, order }) => {
                let new = ACT_AFTER.saturating_add(APART_AHEAD);
                let target = r.after(counts(new));
                // The standing target one high word ahead: its low word
                // behind the counter's at the act, or past the new target's.
                let low = match mixed {
                    Mixed::Passed => earlier(r.after(counts(ACT_AFTER)), APART_LOW),
                    Mixed::Ahead => target.after(counts(APART_LOW)),
                };
                self.load(low.after(HIGH_WORD));
                let (seen, strobe) = match order {
                    Order::Early => {
                        self.prepare(target);
                        self.strobe_at(act, Seen::NONE)
                    }
                    Order::HighFirst | Order::LowFirst => {
                        let seen = self.watch(act, Seen::NONE);
                        if let Order::HighFirst = order {
                            self.one.write_high(target);
                            self.one.write_low(target);
                        } else {
                            self.one.write_low(target);
                            self.one.write_high(target);
                        }
                        let strobe = self.sample();
                        self.one.strobe();
                        (seen, strobe)
                    }
                };
                (seen, strobe, Some(new))
            }
        };
        let (until, due) = match ahead {
            Some(new) => (at(new.saturating_add(WINDOW))?, at(new)?),
            None => (expected(rate, strobe, WINDOW)?, strobe),
        };
        let after = self.watch(until, Seen::NONE);
        Some(Observed {
            before: before_strobe,
            after,
            expected: due,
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
        let standing = reference.target.after(counts(STANDING_AHEAD));
        let expiry = expected(rate, reference.seen, STANDING_AHEAD)?;
        self.load(standing);
        let target = match new {
            New::Future => standing.after(counts(SWEEP_NEW)),
            New::Behind => earlier(standing, SWEEP_NEW),
        };
        self.prepare(target);
        let (seen, strobe) = self.strobe_at(expiry.offset(asked), Seen::NONE);
        let until = expected(
            rate,
            reference.seen,
            STANDING_AHEAD
                .saturating_add(SWEEP_NEW)
                .saturating_add(WINDOW),
        )?;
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
        self.stand(reference, over);
        let target = reference.target.after(counts(ACT_AFTER));
        let due = expected(rate, reference.seen, ACT_AFTER)?;
        self.prepare(target);
        // Ahead by `quarters` at the strobe: the strobe that much before
        // the target's cycle.
        let lead = distance(rate.cycles_of_quarters(quarters.unsigned_abs()))?
            .count()
            .cast_signed();
        let at = due.offset(SignedTicks::new(if quarters >= 0 {
            lead.wrapping_neg()
        } else {
            lead
        }));
        let (_, strobe) = self.strobe_at(at, Seen::NONE);
        let read = self.now().ok()?;
        let seen = self.watch(expected(rate, strobe, WINDOW)?, Seen::NONE);
        Some(Timed::Made {
            strobe: strobe.from(due).count(),
            read: i32::try_from(read.since(target).count().cast_signed()).ok()?,
            alarms: seen.count,
            first: seen.first.map(|cycle| cycle.since(strobe).count()),
        })
    }

    /// Case g′: over a target still ahead, a target `ahead` of the counter.
    fn far(&mut self, ahead: Span, rate: Rate) -> Reached {
        let Ok(now) = self.now() else {
            return Reached::Refused(Refusal::Unverified);
        };
        // The standing target ahead past the window: it cannot fire in it.
        self.load(now.after(counts(WINDOW.saturating_mul(2))));
        self.prepare(now.after(counts(ahead)));
        // Whatever an earlier target raised is acknowledged before the
        // strobe: an alarm at once must stay seen.
        self.alarm.acknowledge();
        let strobe = self.sample();
        self.one.strobe();
        let Some(until) = expected(rate, strobe, WINDOW) else {
            return Reached::Refused(Refusal::NoRate);
        };
        match self.first(until) {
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
        two: Alarm {
            target: mut two,
            interrupt: mut alarm,
        },
        cycles,
        per_micro,
    } = parts;
    let bound = per_micro.saturating_mul(ALARM_BOUND.record_micros());
    let mut answered = 0;
    loop {
        // ORDERING: Acquire: with the boot hart's Release of the request, behind the base.
        let request = REQUEST.load(Ordering::Acquire);
        if request == answered || request.is_multiple_of(2) {
            continue;
        }
        // ORDERING: Acquire, stronger than it needs: the request's own Acquire orders the base.
        let mut target = Count::new(
            u64::from(BASE[0].load(Ordering::Acquire))
                | u64::from(BASE[1].load(Ordering::Acquire)) << 32,
        );
        let (mut loads, mut alarms, mut missed) = (0_u32, 0_u32, 0_u32);
        // ORDERING: Acquire, stronger than it needs: the next request asks for the end alone.
        while REQUEST.load(Ordering::Acquire) == request {
            // Acknowledged before the load: an alarm at once stays seen.
            alarm.acknowledge();
            loads = loads.wrapping_add(1);
            two.load(target);
            target = target.after(counts(LOOP_STEP));
            let start = cycles.sample();
            loop {
                if alarm.raised() {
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
            // ORDERING: Relaxed: the Release of `DONE` below publishes the counts.
            count.store(value, Ordering::Relaxed);
        }
        answered = request.wrapping_add(1);
        // ORDERING: Release: publishes the counts to the boot hart's Acquire of it.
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
    well: oer_hil_agent::SaysWell::Link,
};

/// The console's state: only the console's task touches it.
static WRITER: Place<start::First, oer_hil_agent::Writer> =
    Place::new(oer_hil_agent::Writer::new());

/// What the console answers at once: nothing; every request is a command.
struct Observing;

impl service::Observer for Observing {}

/// The comparators' owner on the boot hart: the bench, the boot's rate,
/// hart 1's loop and the level's task.
struct Owner<'t> {
    bench: Bench,
    rate: Calibrated,
    hart1: Hart1,
    level: crate::level::Level0,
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
            Calibrated::Rate { ticks, cycles } => {
                Some(Rate::new(Ticks::new(ticks), Cycles::new(cycles)))
            }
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
        let Some(tolerance) = distance(rate.cycles_of(TOLERANCE)) else {
            return Ran::Refused(Refusal::NoRate);
        };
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
        oer_portable_machine_riscv::interrupt_free(|| {
            self.bench.far(Span::new(request.ahead), rate)
        })
    }

    async fn concurrent(&mut self, request: Concurrent) -> Looped {
        match (request, self.hart1) {
            (Concurrent::Start, Hart1::Idle { last }) => {
                let Ok(now) = self.bench.now() else {
                    return Looped::Refused(Refusal::Hart1Silent);
                };
                let [low, high]: [u32; 2] =
                    bytemuck::cast(now.after(counts(STANDING_AHEAD)).count());
                // ORDERING: Relaxed: the Release of the request below publishes the base.
                BASE[0].store(low, Ordering::Relaxed);
                BASE[1].store(high, Ordering::Relaxed);
                let request = last.wrapping_add(1);
                // ORDERING: Release: publishes the base to hart 1's Acquire of the request.
                REQUEST.store(request, Ordering::Release);
                self.hart1 = Hart1::Running { request };
                Looped::Started
            }
            (Concurrent::Start, Hart1::Running { .. }) => Looped::Refused(Refusal::Running),
            (Concurrent::Stop, Hart1::Idle { .. }) => Looped::Refused(Refusal::NotRunning),
            (Concurrent::Stop, Hart1::Running { request }) => {
                let stop = request.wrapping_add(1);
                // ORDERING: Release, stronger than it needs: the word carries itself alone.
                REQUEST.store(stop, Ordering::Release);
                let until = self.timer.now().saturating_add(HART1_ANSWER);
                while self.timer.now() < until {
                    // ORDERING: Acquire: with hart 1's Release, behind which its counts lie.
                    if DONE.load(Ordering::Acquire) == stop {
                        self.hart1 = Hart1::Idle { last: stop };
                        let [loads, alarms, missed] =
                            // ORDERING: Relaxed: read behind the Acquire of `DONE`.
                            COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed));
                        return Looped::Stopped {
                            loads,
                            alarms,
                            missed,
                        };
                    }
                    let next = self.timer.now().saturating_add(HART1_LOOK);
                    self.timer.wait_until(next).await;
                }
                Looped::Refused(Refusal::Hart1Silent)
            }
        }
    }

    async fn level_wait(&mut self, request: service::LevelWait) -> service::LevelWaited {
        self.level.wait(request).await
    }

    async fn level_restart(&mut self, request: service::LevelRestart) -> service::LevelRestarted {
        self.level.restart(request.disabled).await
    }

    async fn words(&mut self, _request: service::Words) -> WordsRead {
        WordsRead {
            work: self.bench.enables.work(),
            interrupt: self.bench.enables.interrupts(),
        }
    }
}

/// What the host's link takes at boot.
struct Host<'t> {
    console: Device<ConsoleUsb>,
    hart: OnHart<0>,
    timer: Timer<'t>,
    boot: u64,
    last: Last,
    writer: &'static mut oer_hil_agent::Writer,
    observing: Observing,
    commanding: Owner<'t>,
}

/// The application level's task: the HIL console, which runs each command
/// on the comparators' owner.
async fn serve(host: &mut Host<'_>) {
    let mut console = host.console.on(&host.hart, &host.timer).await;
    oer_hil_agent::serve::<Request, _, _>(
        console.stream(),
        host.boot,
        &host.last,
        IMAGE,
        oer_hil_agent::Mount {
            writer: host.writer,
            observer: &mut host.observing,
            commander: &mut host.commanding,
            lanes: &mut oer_hil_agent::lanes::Lanes::none(),
        },
    )
    .await
}
