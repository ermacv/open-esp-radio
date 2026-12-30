#![no_std]
#![forbid(unsafe_code)]

//! The chip's watchdogs: both timer groups' main watchdogs, the RTC
//! watchdog and the super watchdog, over their IP blocks' devices, and the
//! timer groups' clock words.
//!
//! **The bootstrap.** The ROM arms the RTC watchdog and timer group zero's
//! main watchdog with flash boot protection; the ESP-IDF loader clears both
//! protections and arms the RTC watchdog again (stage 0 an RTC reset, nine
//! seconds by default) before the image runs. [`take_over`] lets the
//! hardware feed the super watchdog, as the loader leaves it, and stops
//! timer group zero's main watchdog; the RTC watchdog stays armed as the
//! loader left it. [`BootWatchdogs::arm`] arms it with the bootstrap's own
//! hold, from the slow clock's measured rate ([`stage0_hold`]), and
//! [`BootWatchdogs::hand_off`] feeds it, the boot's last write before the
//! jump to stage two: no step of a start runs without a watchdog. Every boot wait runs under one deadline below it.
//! Timer group one's main watchdog reads as group zero's behind the ROM, its
//! flash boot protection's bit set and its clocks open
//! (HW_S31_WORDS_BEHIND_THE_ROM_20261230). Nobody clears that bit, and no reset
//! came of it in the nine seconds that a hung bootstrap stood
//! (HW_S31_HUNG_BOOTSTRAP_RESET_20261230), so the bootstrap leaves it alone.
//!
//! **The runtime.** [`arm_runtime`] runs timer group zero's T0 on the
//! crystal and timer group one from its reset, stops both main watchdogs
//! and arms the RTC watchdog with its [`Holds`], in the stages that a
//! [`HangReset`] names; the super watchdog stays as the bootstrap left it. The image's executor feeds the RTC watchdog
//! from a task ([`feed_every`], every [`RTC_WATCHDOG_FEED_PERIOD`]) for
//! good: its end is the chip's reset.
//!
//! SOURCE: ESP-IDF 4d80c1b2
//! `components/bootloader_support/src/bootloader_init.c:76-110`
//! (`bootloader_config_wdt`: the RTC watchdog's flash boot protection
//! cleared, the RTC watchdog armed for `CONFIG_BOOTLOADER_WDT_TIME_MS`, then
//! timer group zero's protection cleared),
//! `components/bootloader/Kconfig.projbuild:311-315` (9000 ms by default),
//! `components/esp_system/startup_funcs.c:145-153` (the application
//! disables the RTC watchdog once it runs) and
//! `components/bootloader_support/src/esp32s31/bootloader_esp32s31.c:118-123`
//! (the super watchdog fed by the hardware).

#[cfg(test)]
extern crate std;

use oer_ip_espressif_rtc_wdt_block as rtc_wdt;
pub use oer_ip_espressif_rtc_wdt_block::{SlowTicks, Stage0Hold, Stage1Hold};
use oer_ip_espressif_rtc_wdt_block::{Stage0, Stage1, StageAction};
pub use oer_ip_espressif_timg_block::ShutWatchdog;
use oer_ip_espressif_timg_block::{MainWatchdog, registers::clocks};
use oer_portable_machine_mmio::{Placement, StandsOn};
use oer_portable_time_values::{CounterRate, Duration};
use oer_portable_values_counter::Hertz;
pub use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{
    TimerGroup0Clock, TimerGroup0Kept, TimerGroup1Clock, TimerGroup1Found,
};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{TimerGroup0Lent, TimerGroup1Open};
use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::WatchdogPlaced;

#[cfg(test)]
mod tests;

/// The chip's RTC watchdog, as found.
pub type RtcWatchdog<P = WatchdogPlaced> = rtc_wdt::RtcWatchdog<P>;
/// The chip's RTC watchdog, armed.
pub type ArmedRtcWatchdog<P = WatchdogPlaced> = rtc_wdt::ArmedRtcWatchdog<P>;
/// The chip's super watchdog.
pub type SuperWatchdog<P = WatchdogPlaced> = rtc_wdt::SuperWatchdog<P>;

/// The widest reset the RTC watchdog has: the RTC domain's, and with it the
/// whole chip's. What waits in the bootstrap waits for a clock or a supply,
/// which this reset cleans, so it is the bootstrap's one stage.
///
/// SOURCE: ESP-IDF 4d80c1b2 `bootloader_init.c:96` (the loader's backstop
/// resets the RTC domain).
const WIDEST: StageAction = StageAction::ResetRtc;

/// What the runtime's watchdog does to a program that hangs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HangReset {
    /// Stage 0 resets the HP system, which keeps where hart 0 stood for
    /// the ROM to say and leaves the console on its line. It leaves the PMU
    /// too: a boot hart that is held there does not start, so stage 1 resets
    /// the RTC domain [`NEXT_BUDGET`] after it. A start that runs arms the
    /// watchdog anew before that.
    ///
    /// SOURCE: the register evidence `HW_S31_WATCHDOG_TWO_STAGES_20261224`
    /// and `HW_S31_SAVED_PC_OUTLIVES_A_SYSTEM_RESET_20261224`.
    SystemThenRtc,
    /// Stage 0 resets the RTC domain, and where the program hung is lost.
    Rtc,
}

/// Stage two's RTC watchdog budget: the reset follows this long after the
/// last feed. It is the ESP-IDF loader's default backstop, the one the
/// bootstrap's boot waits run under.
///
/// SOURCE: ESP-IDF 4d80c1b2 `components/bootloader/Kconfig.projbuild:311-315`
/// (`CONFIG_BOOTLOADER_WDT_TIME_MS`, 9000 by default).
pub const RTC_WATCHDOG_BUDGET: Duration = Duration::from_millis(9_000);

/// How often the executor's task feeds the RTC watchdog: well inside its
/// budget, so a late poll of a few seconds still feeds in time.
pub const RTC_WATCHDOG_FEED_PERIOD: Duration = Duration::from_millis(1_000);

/// How long after stage 0's reset the RTC domain's follows, on a chip that
/// did not start by then. One that starts arms the watchdog anew well inside
/// a second, so this is only waited out by one that cannot.
///
/// SOURCE: the register evidence `HW_S31_WATCHDOG_TWO_STAGES_20261224`.
pub const NEXT_BUDGET: Duration = Duration::from_millis(4_000);

/// The holds of the runtime's watchdog, counted on the slow clock at the rate the
/// bootstrap measured.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Holds {
    first: Stage0Hold,
    next: Stage1Hold,
}

impl Holds {
    /// [`RTC_WATCHDOG_BUDGET`] and [`NEXT_BUDGET`] at `rate`; `None` when a word cannot
    /// carry one.
    pub const fn at(rate: Hertz) -> Option<Self> {
        match (
            stage0_hold(rate, RTC_WATCHDOG_BUDGET),
            Stage1Hold::of(ticks(rate, NEXT_BUDGET)),
        ) {
            (Some(first), Some(next)) => Some(Self { first, next }),
            (Some(_) | None, _) => None,
        }
    }
}

/// Stage 0's hold for a reset `timeout` after the last feed, counted on a
/// slow clock measured at `rate`: the timeout's ticks, rounded up. On a chip
/// whose eFuse selects the longer delay the reset follows twice the
/// timeout ([`Stage0Hold`]). `None` when the word cannot carry it.
pub const fn stage0_hold(rate: Hertz, timeout: Duration) -> Option<Stage0Hold> {
    Stage0Hold::of(ticks(rate, timeout))
}

/// The ticks of `timeout` on a slow clock at `rate`, rounded up. A span past 64 bits is held
/// at them, and is past what any hold's word carries too.
const fn ticks(rate: Hertz, timeout: Duration) -> SlowTicks {
    /// The slow clock, whose ticks the words count.
    enum SlowClock {}
    SlowTicks::new(
        CounterRate::<SlowClock>::new(rate)
            .ticks_up(timeout)
            .count(),
    )
}

/// The bootstrap's watchdogs, timer group zero's main watchdog `M` stopped, its group
/// open by the guard `G` for its other user, and the super watchdog `S` fed by the hardware: the RTC watchdog `R` as
/// the loader left it after [`take_over`], armed by the bootstrap after
/// [`arm`](Self::arm), which shuts the group.
#[must_use = "the armed RTC watchdog resets the chip unless the boot feeds it and hands it on"]
pub struct BootWatchdogs<G, M, R, S> {
    group0: G,
    main0: M,
    rtc: R,
    super_watchdog: S,
}

/// [`BootWatchdogs`]' place of a group's guard that ended.
pub struct GroupShut(());

impl<G, M, R, S> BootWatchdogs<G, M, R, S> {
    /// The proof that timer group zero's bus clock is open, for the group's other user in the bootstrap.
    pub const fn group0(&self) -> &G {
        &self.group0
    }
}

/// The hold of a reset that is asked for: some 26 ms at the slow clock's usual rate, which
/// nobody measured yet, and twice that on a chip whose eFuse selects the longer delay
/// ([`Stage0Hold`]).
///
/// SOURCE: the host tool `espflash` 4.5.0 `src/target/mod.rs:264-298` (`rtc_wdt_reset`: the
/// chip reset by this watchdog, 2000 in its first hold), whose word this gives; the register evidence
/// `HW_S31_WATCHDOG_RESETS_AT_ONCE_20261224`.
const AT_ONCE: Stage0Hold = match Stage0Hold::of(SlowTicks::new(4_000)) {
    Some(hold) => hold,
    None => panic!("a hold's word carries four thousand ticks"),
};

/// Reset the RTC domain, and with it the chip, at once: the watchdog armed with its short
/// hold. Nothing feeds it.
pub fn reset_all<P: Placement>(rtc: RtcWatchdog<P>) -> ArmedRtcWatchdog<P> {
    rtc.arm(
        Stage0 {
            hold: AT_ONCE,
            action: WIDEST,
        },
        None,
    )
}

/// Take the watchdogs over at the bootstrap's start: the super watchdog fed
/// by the hardware, then timer group zero opened, before the first word of the group, and its
/// main watchdog stopped; the RTC watchdog left as found.
pub fn take_over<G: Placement, P, Q: Placement, R: Placement>(
    group0: TimerGroup0Clock<G>,
    mut main0: ShutWatchdog<P>,
    rtc: RtcWatchdog<Q>,
    mut super_watchdog: SuperWatchdog<R>,
) -> BootWatchdogs<TimerGroup0Kept<G>, ShutWatchdog<P>, RtcWatchdog<Q>, SuperWatchdog<R>>
where
    P: Placement + StandsOn<clocks::Bus, TimerGroup0Kept<G>>,
{
    super_watchdog.feed_automatically();
    let group0 = group0.into_open();
    MainWatchdog::new(main0.opened(&group0)).stop();
    BootWatchdogs {
        group0,
        main0,
        rtc,
        super_watchdog,
    }
}

impl<G, M, Q: Placement, S> BootWatchdogs<G, M, RtcWatchdog<Q>, S> {
    /// Shut timer group zero, whose last use in the bootstrap measured the rate that `hold` comes from, and
    /// arm the RTC watchdog as the bootstrap's own backstop, `hold` from
    /// now: stage 0 resets the RTC domain, flash boot protection off. It
    /// replaces the loader's arming, its set-up: the hold comes from a rate
    /// the bootstrap measures, so it is written whatever the loader left.
    pub fn arm(self, hold: Stage0Hold) -> BootWatchdogs<GroupShut, M, ArmedRtcWatchdog<Q>, S> {
        let Self {
            group0,
            main0,
            rtc,
            super_watchdog,
        } = self;
        drop(group0);
        BootWatchdogs {
            group0: GroupShut(()),
            main0,
            rtc: rtc.arm(
                Stage0 {
                    hold,
                    action: WIDEST,
                },
                None,
            ),
            super_watchdog,
        }
    }
}

impl<M, Q: Placement, S> BootWatchdogs<GroupShut, M, ArmedRtcWatchdog<Q>, S> {
    /// Feed the RTC watchdog, the boot's last write before the jump to stage two. It stays
    /// armed: its hold is counted anew until stage two, which takes the watchdogs over from
    /// the reset's claim, arms it for itself.
    pub fn hand_off(self) {
        let Self {
            group0: _,
            main0,
            mut rtc,
            super_watchdog,
        } = self;
        rtc.feed();
        drop((main0, rtc, super_watchdog));
    }
}

/// Arm the runtime's watchdogs: each timer group opened, its main watchdog stopped, and the group shut,
/// timer group one behind a reset (which restores the flash boot protection, so the stop follows it); then
/// the RTC watchdog armed with `holds` in the stages of `hang`. The groups' clock words
/// come back shut, for who takes a group's timer. Each main watchdog is that of the
/// group whose clock word stands beside it; the two exchanged do not compile:
///
/// ```compile_fail,E0277
/// # use oer_portable_machine_mmio::At;
/// # use oer_soc_espressif_esp32s31_drivers_watchdog::*;
/// # use oer_soc_espressif_esp32s31_pac::instances::{Timg0, Timg1};
/// fn exchanged(
///     (group0, group1): (&mut TimerGroup0Clock, TimerGroup1Found),
///     (main0, main1): (&mut ShutWatchdog<At<Timg0>>, &mut ShutWatchdog<At<Timg1>>),
///     (rtc, holds): (RtcWatchdog, Holds),
/// ) {
///     let _ = arm_runtime(group0, group1, main1, main0, rtc, holds, HangReset::Rtc);
/// }
/// ```
pub fn arm_runtime<A: Placement, B: Placement, C, D, E: Placement>(
    group0: &mut TimerGroup0Clock<A>,
    group1: TimerGroup1Found<B>,
    main0: &mut ShutWatchdog<C>,
    main1: &mut ShutWatchdog<D>,
    rtc: RtcWatchdog<E>,
    holds: Holds,
    hang: HangReset,
) -> (TimerGroup1Clock<B>, ArmedRtcWatchdog<E>)
where
    C: Placement + for<'g> StandsOn<clocks::Bus, TimerGroup0Lent<'g, A>>,
    D: Placement + for<'g> StandsOn<clocks::Bus, TimerGroup1Open<'g, B>>,
{
    MainWatchdog::new(main0.opened(&group0.open())).stop();
    let group1 = group1.from_reset(|open| MainWatchdog::new(main1.opened(open)).stop());
    (group1, arm(rtc, holds, hang))
}

/// Arm `rtc` for the runtime in the stages of `hang`.
fn arm<P: Placement>(rtc: RtcWatchdog<P>, holds: Holds, hang: HangReset) -> ArmedRtcWatchdog<P> {
    let (action, second) = match hang {
        HangReset::SystemThenRtc => (
            StageAction::ResetSystem,
            Some(Stage1 {
                hold: holds.next,
                action: WIDEST,
            }),
        ),
        HangReset::Rtc => (WIDEST, None),
    };
    rtc.arm(
        Stage0 {
            hold: holds.first,
            action,
        },
        second,
    )
}

/// Feed `watchdog` now and then every `period` on `timer`, for good: the
/// body of the executor task that keeps the image alive. A task that is not
/// polled stops feeding and the watchdog resets the chip. Nothing else ends it: a
/// deadline past the end of the axis is its end.
pub async fn feed_every<P: Placement>(
    mut watchdog: ArmedRtcWatchdog<P>,
    timer: &impl oer_portable_time_contracts_clock::Timer,
    period: Duration,
) -> ! {
    loop {
        watchdog.feed();
        timer.wait_until(timer.now().saturating_add(period)).await;
    }
}
