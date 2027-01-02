//! The PSRAM out of its clocks and back, with a sleep between or none: the program's code and data lie in it, and a
//! pattern beside them, written anew before each turn and read behind it.

use oer_hil_services_light_sleep::{Ended, How, PATTERN_WORDS, Part, Rest, Rested, Sleep, Turns};
use oer_portable_machine_mmio::RegisterOwner as _;
use oer_portable_machine_mmio::write_volatile;
use oer_portable_memory_placement::retained::RetainedGuard;
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::{DomainDuration, Duration};
use oer_soc_espressif_esp32s31_composition::{console::ConsoleClock, start::Timer};
use oer_soc_espressif_esp32s31_drivers_baseband_pll as baseband_pll;
use oer_soc_espressif_esp32s31_drivers_cache::L1Cache;
use oer_soc_espressif_esp32s31_drivers_cpu_clock::{self as cpu_clock, CpuClockDevices};
use oer_soc_espressif_esp32s31_hal::system::{
    boot::{BOOT_BUDGET, BootClockTree, CpuProfile, RunningClocks},
    radio_parts::RadioParts,
};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{
    Reference160Open, Share, Shares, holder, node,
};
use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::{LpFastClock, LpFastSource};
use oer_soc_espressif_esp32s31_ip_pmu_block::{ActivePower, CoreSupply, ModemGating, SarSide};
use oer_soc_espressif_family_boot::wait::BootDeadline;

use crate::{
    asleep::{Sleeper, deep, with},
    psram::{Cycles, Psram},
    record,
    voltage::Voltage,
};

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
}

/// What the turns are for.
pub enum Asked<'a> {
    Rest(Rest),
    Sleep(Sleep, &'a mut Sleeper),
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
            Asked::Sleep(sleep, sleeper) => {
                if let Some(mut kept) = record::Kept::new(sleep, sleeper.rate().get()) {
                    let supply = &mut owners.voltage.parts.supply;
                    let deep = deep(sleep.how);
                    if deep {
                        lent.harts(supply, Harts::Crystal, timer);
                        lent.as_the_vendor_awake(sleep.how, timer);
                        lent.lp_fast(LpFastSource::RcFast, timer);
                    }
                    lent.keep_baseband_i2c();
                    let (_, before) = lent.baseband_pll(timer);
                    kept.pll(before, None);
                    for turn in 0..sleep.times {
                        kept.begins();
                        let pattern = written(pattern, turn.into());
                        let next = sleeper.next(sleep.for_ms, sleep.how);
                        let (ended, steps) = if deep {
                            let slept = lent.psram.unclocked(
                                lent.tree,
                                lent.parts,
                                lent.cache,
                                #[inline(always)]
                                |_| next.take(),
                            );
                            slept.unwrap_or((Ended::NotAsked, 0))
                        } else {
                            oer_portable_machine_riscv::interrupt_free(|| next.take())
                        };
                        kept.ended(ended, steps, wrong(pattern, turn.into()));
                        let (open, behind) = lent.baseband_pll(timer);
                        last = open;
                        kept.pll(before, behind);
                        // The system timer stands in a deep sleep, and the executor feeds the watchdog by it.
                        let fed = turn % SLEEPS_PER_FEED == 0;
                        waited(timer, if fed { A_FEED } else { BETWEEN }).await;
                    }
                    if deep {
                        lent.lp_fast(LpFastSource::Xtal, timer);
                        lent.harts(supply, Harts::Pll, timer);
                    }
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

/// How many sleeps, of a second at most, lie between two waits of [`A_FEED`]: the watchdog's hold is nine.
const SLEEPS_PER_FEED: u16 = 4;
/// Longer than the executor's period of feeding.
const A_FEED: Duration = Duration::from_millis(1_100);
/// The executor runs between two turns.
const BETWEEN: Duration = Duration::from_millis(1);

/// What one turn is lent.
struct Lent<'a> {
    psram: &'a mut Psram,
    parts: &'a mut RadioParts,
    cache: &'a mut L1Cache,
    tree: &'a mut BootClockTree,
}

/// Longer than the microsecond that the analog bus of the converters stays in its reset.
const SAR_RESET: Duration = Duration::from_micros(2);

/// Longer than the 3 microseconds that the vendor gives the switch of the LP system's fast clock.
const LP_FAST_SWITCH: Duration = Duration::from_micros(5);

/// What the harts run from.
#[derive(Clone, Copy)]
enum Harts {
    Crystal,
    Pll,
}

impl Lent<'_> {
    /// The harts to the crystal, their PLL off, or back by the bootstrap's own set-up. Where a clock does not
    /// come the hart is kept, and the watchdog ends it.
    fn harts(&mut self, supply: &mut CoreSupply, to: Harts, timer: &Timer<'_>) {
        let mut active = ActivePower::new(self.parts.radio_phy.pmu_active_ck_power.lent());
        let devices = CpuClockDevices {
            clocks: &mut self.tree.clocks,
            divider: &mut self.tree.divider,
            gates: &mut self.tree.gates,
            power: &mut self.tree.power,
            active: &mut active,
            supply,
        };
        let deadline = BootDeadline::start(timer, BOOT_BUDGET);
        let there = match to {
            Harts::Crystal => cpu_clock::take_down(devices, cpu_clock::WAITS, &deadline),
            Harts::Pll => {
                let profile = CpuProfile::DEFAULT.clock();
                cpu_clock::bring_up(
                    devices,
                    profile.root,
                    profile.dividers,
                    profile.pll,
                    cpu_clock::WAITS,
                    &deadline,
                )
                .map(|_| ())
            }
        };
        if there.is_err() {
            starve(timer);
        }
    }

    /// The baseband's analog I2C powered in the PMU's active state, to which a wake returns: as the vendor has it, and
    /// the start of this program has not.
    fn keep_baseband_i2c(&mut self) {
        let mut word = self.parts.radio_phy.pmu_active_ck_power.lent();
        word.modify_hp_active_hp_ck_power(|w| {
            w.set_hp_active_xpd_bb_i2c();
        });
    }

    /// The LP system's fast clock from `source`: a sleep that switches the crystal off needs another under the power
    /// unit.
    ///
    /// SOURCE: ESP-IDF b30ad8ba `components/esp_hw_support/port/esp32s31/Kconfig.rtc:36-55` (the RC oscillator by default;
    /// the crystal as this clock keeps it powered in a sleep) and `rtc_clk.c:137-141`.
    fn lp_fast(&mut self, source: LpFastSource, timer: &Timer<'_>) {
        LpFastClock::new(self.parts.radio_clocks.lp_aon_radio_clock.lent()).select(source);
        let end = timer.now().saturating_add(LP_FAST_SWITCH);
        while timer.now() < end {}
    }

    /// What the vendor has in the active state beside it: the harts' PLL powered by a wake, the modem's clocks gated as
    /// for an active modem, and the analog bus of the converters powered.
    fn as_the_vendor_awake(&mut self, how: How, timer: &Timer<'_>) {
        if with(how, Part::HartsPll) {
            ActivePower::new(self.parts.radio_phy.pmu_active_ck_power.lent()).keep_cpu_pll();
        }
        if with(how, Part::ModemClocks) {
            ModemGating::new(self.parts.radio_clocks.pmu_modem_gating.lent()).gate_as_active();
        }
        if with(how, Part::ConverterBus) {
            SarSide::new(self.parts.temperature_sensor.pmu_sar_i2c.lent()).power_on(|| {
                let end = timer.now().saturating_add(SAR_RESET);
                while timer.now() < end {}
            });
        }
    }

    /// The 480 MHz PLL calibrated, and how long it took; none where it did not within its wait. The gate of its 160 MHz
    /// reference is open behind it.
    fn baseband_pll(&mut self, timer: &Timer<'_>) -> (Reference160Open, Option<u32>) {
        let mut active = ActivePower::new(self.parts.radio_phy.pmu_active_ck_power.lent());
        let devices = baseband_pll::Devices {
            clocks: &mut self.tree.clocks,
            gates: &mut self.tree.gates,
            power: &mut self.tree.power,
            active: &mut active,
        };
        let began = timer.now();
        let deadline = BootDeadline::start(timer, BOOT_BUDGET);
        match baseband_pll::bring_up(devices, &deadline) {
            Ok(last) => {
                let took = timer.now().saturating_duration_since(began).as_micros();
                (last, u32::try_from(took).ok())
            }
            Err(_) => (self.tree.clocks.open_reference_160m(), None),
        }
    }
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
    let rested = lent
        .psram
        .unclocked(lent.tree, lent.parts, lent.cache, |clock| held(clock, time));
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
