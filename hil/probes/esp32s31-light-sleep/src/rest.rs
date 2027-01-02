//! The PSRAM out of its clocks and back, with a sleep between or none: the program's code and data lie in it, and a
//! pattern beside them, written anew before each turn and read behind it.

use oer_hil_services_light_sleep::{Ended, How, PATTERN_WORDS, Rest, Rested, Sleep, Turns};
use oer_portable_machine_mmio::{RegisterOwner as _, write_volatile};
use oer_portable_memory_placement::retained::RetainedGuard;
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::{DomainDuration, Duration};
use oer_soc_espressif_esp32s31_composition::{
    console::ConsoleClock,
    start::{Timer, memory_without_clock, program_fault},
};
use oer_soc_espressif_esp32s31_drivers_cache::L1Cache;
use oer_soc_espressif_esp32s31_hal::{
    peripherals::{system_timer::Enables, timer_group::ShutAlarm0},
    power::sleep::{Depth, SleepRegisters},
    system::{
        boot::{BootClockTree, RunningClocks},
        cores::Cores,
        radio_parts::RadioParts,
        root::{Hart1Parts, SlowClockParts},
    },
};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{Share, Shares, holder, node};
use oer_soc_espressif_esp32s31_ip_pmu_block::ActivePower;
use oer_soc_espressif_esp32s31_sleep::{self as light_sleep, Cycles, Psram};
use oer_soc_espressif_family_drivers_pmu::sleep::{
    Outcome, RejectCauses, SleepError, Slept, WakeCauses,
};
use oer_soc_espressif_family_platform_runtime::{Name, name};

use crate::{late::Late, record, voltage::Voltage};

oer_soc_espressif_family_contracts_layout::retained_static! {
    static RECORD: Words;
}

/// What tells a record from what another image, or none, left here.
const MARK: u32 = 0x7073_7265;

/// The record as the memory has it: every bit pattern is a value.
#[derive(Clone, Copy, bytemuck::AnyBitPattern)]
#[repr(C)]
struct Words {
    mark: u32,
    asked: u32,
    for_ms: u32,
    begun: u32,
    ended: u32,
    refused: u32,
    wrong: u32,
    shortest_us: u32,
    longest_us: u32,
}

/// The record held by one request.
struct Kept(RetainedGuard<'static, Words>);

impl Kept {
    /// A new record; none while another has it, which none does.
    fn new(asked: Rest) -> Option<Self> {
        let mut words = RECORD.try_lock()?;
        let new = Words {
            mark: MARK,
            asked: asked.times.into(),
            for_ms: asked.for_ms,
            begun: 0,
            ended: 0,
            refused: 0,
            wrong: 0,
            shortest_us: u32::MAX,
            longest_us: 0,
        };
        write_volatile(&mut *words, new);
        Some(Self(words))
    }

    fn change(&mut self, change: impl FnOnce(&mut Words)) {
        let mut words = *self.0;
        change(&mut words);
        write_volatile(&mut *self.0, words);
    }
}

/// The record of the last request, of this start or one before.
pub fn last() -> Rested {
    let words = RECORD
        .try_lock()
        .map(|words| *words)
        .filter(|words| words.mark == MARK);
    let count = |word: u32| u16::try_from(word).unwrap_or(u16::MAX);
    Rested {
        last: words.map(|words| Turns {
            asked: count(words.asked),
            for_ms: words.for_ms,
            begun: count(words.begun),
            ended: count(words.ended),
            refused: count(words.refused),
            wrong: words.wrong,
            shortest_us: words.shortest_us,
            longest_us: words.longest_us,
        }),
    }
}

/// The pattern's words.
pub type Pattern = [u32; PATTERN_WORDS];

/// The pattern of one turn: each word by its place and the turn.
fn words_of(turn: u32) -> impl Iterator<Item = u32> {
    (0_u32..).map(move |at| at.wrapping_mul(0x9e37_79b1) ^ turn.wrapping_mul(0x0101_0101))
}

/// What a turn takes, each but the console's share, which comes with the console's rest.
pub struct Owners {
    pub clocks: RunningClocks,
    pub flash: Share<node::BasebandPll, holder::Flash>,
    pub radio: Share<node::Reference160, holder::Radio>,
    pub crypto: Share<node::Reference240, holder::Crypto>,
    /// The radio's parts, at rest: no radio runs in this image.
    pub parts: RadioParts,
    pub voltage: Voltage,
    pub psram: Psram,
    pub cache: L1Cache,
    /// For a program that ends itself.
    pub cores: Cores,
}

/// What a sleep is asked by, beside what it stops.
pub struct By {
    pub registers: SleepRegisters,
    pub slow_clock: SlowClockParts,
    /// The slow clock's counter lies in its group.
    pub timer_group: ShutAlarm0,
    /// Hart 1 was never started.
    pub hart1: Hart1Parts,
    /// The system timer's load.
    pub enables: Enables,
    pub late: Late,
    pub shelves: &'static mut record::Shelves,
}

/// What the turns are for.
pub enum Asked<'a> {
    Rest(Rest),
    Sleep(Sleep, &'a mut By),
}

impl Owners {
    /// The turns of `asked`, with `console`, whose device is off USB, and the voltage's loop stopped meanwhile. In a
    /// rest the 480 MHz PLL runs on, so the flash does too, which nobody reads meanwhile. A sleep switches it
    /// off, and its wake on.
    pub async fn turns(
        self,
        console: ConsoleClock,
        pattern: &mut Pattern,
        asked: Asked<'_>,
        timer: &Timer<'_>,
    ) -> (Self, ConsoleClock) {
        let mut owners = self;
        owners.voltage.stop();
        let shares = Shares {
            flash: owners.flash,
            console,
            radio: owners.radio,
            voltage: owners.voltage.share,
            crypto: owners.crypto,
        };
        let mut tree = owners.clocks.rejoin(shares, &mut owners.parts).tree;
        let mut last = tree.clocks.open_reference_160m();
        let mut lent = Lent {
            psram: &mut owners.psram,
            parts: &mut owners.parts,
            cache: &mut owners.cache,
            tree: &mut tree,
        };
        match asked {
            Asked::Rest(rest) => {
                let time = Duration::from_millis(rest.for_ms);
                if let Some(mut kept) = Kept::new(rest) {
                    for turn in 0..rest.times {
                        one(&mut lent, pattern, (turn.into(), time), &mut kept, timer);
                        waited(timer, BETWEEN).await;
                    }
                }
            }
            Asked::Sleep(sleep, by) => {
                if let Some(mut kept) = record::Kept::new(sleep) {
                    by.shelves.empty();
                    for turn in 0..sleep.times {
                        kept.begins();
                        let pattern = written(pattern, turn.into());
                        by.late.arm(sleep.alarm_ms);
                        let lent_to_it = light_sleep::Owners {
                            tree: lent.tree,
                            supply: &mut owners.voltage.parts.supply,
                            radio: lent.parts,
                            psram: lent.psram,
                            cache: lent.cache,
                            hart1: &by.hart1,
                            timer: &mut by.enables,
                            registers: &mut by.registers,
                            slow_clock: &mut by.slow_clock,
                            timer_group: &mut by.timer_group,
                        };
                        let ended = light_sleep::sleep(
                            lent_to_it,
                            of(sleep),
                            timer,
                            by.late.clock.latch(),
                            memory_without_clock,
                        );
                        let awake = by.late.clock.count();
                        let (outcome, reference, pll, rate, given, spans) = match ended {
                            light_sleep::Ended::Up {
                                outcome,
                                reference,
                                calibrated,
                                rate,
                                given,
                                memory,
                                all,
                            } => (outcome, reference, calibrated, rate, given, [memory, all]),
                            light_sleep::Ended::Down { outcome, lost } => {
                                let (how, steps) = told(outcome);
                                kept.ended(how, steps, wrong(pattern, turn.into()));
                                program_fault(owners.cores, named(lost))
                            }
                        };
                        last = reference;
                        let (how, steps) = told(outcome);
                        kept.ended(how, steps, wrong(pattern, turn.into()));
                        let [memory, all] = spans;
                        if let (Some(rate), true) = (rate, steps > 0) {
                            let asleep = u64::from(steps).saturating_mul(1_000_000)
                                / core::num::NonZeroU64::new(rate.get().into())
                                    .unwrap_or(core::num::NonZeroU64::MIN);
                            let late = asleep
                                .saturating_sub(u64::from(sleep.for_ms).saturating_mul(1_000));
                            by.shelves.put([
                                u32::try_from(late).unwrap_or(u32::MAX),
                                micros(memory),
                                micros(all),
                            ]);
                        }
                        if let Some(rate) = rate {
                            kept.measured(rate.get());
                        }
                        kept.back(micros(pll), micros(given));
                        // The executor feeds the watchdog by the system timer, which has the slept time again.
                        waited(timer, BETWEEN).await;
                        let (times, after) = by.late.came(awake);
                        kept.alarmed(times, after);
                    }
                    kept.timed(by.shelves.told());
                }
            }
        }
        let (tree, shares) = tree.share_out(last);
        owners.clocks = tree.running();
        owners.flash = shares.flash;
        owners.radio = shares.radio;
        owners.crypto = shares.crypto;
        owners.voltage.share = shares.voltage;
        owners.voltage.start(timer);
        (owners, shares.console)
    }
}

async fn waited(timer: &Timer<'_>, time: Duration) {
    if let Some(until) = timer.now().checked_add(time) {
        timer.wait_until(until).await;
    }
}

/// The executor runs between two turns.
const BETWEEN: Duration = Duration::from_millis(2);

/// What one turn is lent.
struct Lent<'a> {
    psram: &'a mut Psram,
    parts: &'a mut RadioParts,
    cache: &'a mut L1Cache,
    tree: &'a mut BootClockTree,
}

/// What did not come back, for the next start to tell.
const fn named(lost: light_sleep::Lost) -> Name<32> {
    match lost {
        light_sleep::Lost::HartsPll(_) => name!("harts-pll-lost"; 32),
        light_sleep::Lost::LpClock(_) => name!("lp-clock-lost"; 32),
        light_sleep::Lost::BasebandPll(_) => name!("baseband-pll-lost"; 32),
    }
}

/// `sleep` as the driver is asked for it.
const fn of(sleep: Sleep) -> light_sleep::Asked {
    light_sleep::Asked {
        depth: match sleep.how {
            How::Shallow => Depth::Shallow,
            How::Mapped { maps, system, .. } => Depth::Mapped { maps, system },
            How::Deep => Depth::Deep,
        },
        length: Duration::from_millis(sleep.for_ms),
        late: LATE,
    }
}

/// How long past its target a sleep may be without an outcome before it is told so.
const LATE: Duration = Duration::from_millis(1_000);

/// How a sleep ended, and its steps of the slow clock.
fn told(outcome: Result<Slept, light_sleep::Failure>) -> (Ended, u32) {
    match outcome {
        Ok(slept) => {
            let steps = slept.resumed.since(slept.requested).count();
            let ended = match slept.outcome {
                Outcome::Woke {
                    causes: WakeCauses(causes),
                } => Ended::Woke(causes),
                Outcome::Rejected {
                    causes: RejectCauses(causes),
                } => Ended::Refused(causes),
            };
            (ended, u32::try_from(steps).unwrap_or(u32::MAX))
        }
        Err(light_sleep::Failure::Request(SleepError::NoOutcome { .. })) => (Ended::NoOutcome, 0),
        Err(_) => (Ended::NotAsked, 0),
    }
}

fn micros(time: Duration) -> u32 {
    u32::try_from(time.as_micros()).unwrap_or(u32::MAX)
}

/// Keep the hart, so that nothing feeds the watchdog, which resets the chip.
pub fn starve(timer: &Timer<'_>) -> ! {
    loop {
        let _ = timer.now();
    }
}

/// The pattern of `turn` written. The compiler may not say by itself what the words hold behind it.
fn written(pattern: &mut Pattern, turn: u32) -> &mut Pattern {
    for (word, value) in pattern.iter_mut().zip(words_of(turn)) {
        *word = value;
    }
    core::hint::black_box(pattern)
}

/// The words that are not `turn`'s.
fn wrong(pattern: &Pattern, turn: u32) -> u32 {
    let words = pattern.iter().zip(words_of(turn));
    let wrong = words.filter(|(word, value)| **word != *value).count();
    u32::try_from(wrong).unwrap_or(u32::MAX)
}

/// One turn: the pattern written, the clocks off for as long as it is told, the pattern read.
fn one(
    lent: &mut Lent<'_>,
    pattern: &mut Pattern,
    (turn, time): (u32, Duration),
    kept: &mut Kept,
    timer: &Timer<'_>,
) {
    let pattern = written(pattern, turn);
    kept.change(|words| words.begun = words.begun.saturating_add(1));
    let began = timer.now();
    let rested = {
        let mut active = ActivePower::new(lent.parts.radio_phy.pmu_active_ck_power.lent());
        let under = light_sleep::Lent {
            clocks: &mut lent.tree.clocks,
            divider: &mut lent.tree.memory_divider,
            gates: &mut lent.tree.gates,
            power: &mut lent.tree.power,
            active: &mut active,
            low_power: &mut lent.parts.radio_clocks.modem_lpcon_chip_clocks,
            modem: &mut lent.parts.radio_clocks.modem_syscon_clocks,
            bus: &mut lent.parts.analog_bus,
            cache: lent.cache,
        };
        lent.psram
            .unclocked(under, |clock| held(clock, time), memory_without_clock)
    };
    let took = timer.now().saturating_duration_since(began).as_micros();
    let took = u32::try_from(took).unwrap_or(u32::MAX);
    let wrong = wrong(pattern, turn);
    kept.change(|words| {
        words.ended = words.ended.saturating_add(1);
        if rested.is_err() {
            words.refused = words.refused.saturating_add(1);
        }
        words.wrong = words.wrong.saturating_add(wrong);
        words.shortest_us = words.shortest_us.min(took);
        words.longest_us = words.longest_us.max(took);
    });
}

/// Nothing for `time`, by the hart's cycles.
#[inline(always)]
fn held(clock: &Cycles, time: Duration) {
    let end = clock
        .now()
        .saturating_add(DomainDuration::from_micros(time.as_micros()));
    while clock.now() < end {}
}

/// The sleeps of `sleep` with the console on: the request alone, for the tree's shares stay where they are.
pub async fn under_the_console(sleep: Sleep, by: &mut By, timer: &Timer<'_>) {
    use oer_portable_time_values::CounterRate;
    use oer_soc_espressif_family_drivers_pmu::sleep as asleep;
    let Some(rate) = oer_soc_espressif_family_platform_runtime::starts::slow_clock() else {
        return;
    };
    let (Some(mut kept), Some(waits)) = (
        record::Kept::new(sleep),
        oer_soc_espressif_esp32s31_hal::power::sleep::SlowWaits::at(rate),
    ) else {
        return;
    };
    let clocks = match sleep.how {
        How::Mapped { system: false, .. } => asleep::SleepClocks::Gated,
        _ => asleep::SleepClocks::Running,
    };
    let rate = CounterRate::<asleep::SlowClock>::new(rate);
    for _ in 0..sleep.times {
        kept.begins();
        let outcome = oer_portable_machine_riscv::interrupt_free(|| {
            let mut words = by.registers.with_waits(waits, of(sleep).depth);
            let wake_at = asleep::now(&mut words).after(rate.ticks_up(of(sleep).length));
            let request = asleep::SleepRequest {
                wake_at,
                give_up_after: wake_at.after(rate.ticks_up(LATE)),
                clocks,
            };
            asleep::sleep_until(&mut words, request)
        });
        let (how, steps) = told(outcome.map_err(light_sleep::Failure::Request));
        kept.ended(how, steps, 0);
        waited(timer, BETWEEN).await;
    }
}
