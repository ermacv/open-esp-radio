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
//! [`BootWatchdogs::hand_off`] disarms it, the boot's last write before the
//! jump to stage two. Every boot wait runs under one deadline below it.
//! Timer group one's main watchdog is not armed by the ROM and its bus clock
//! is gated at reset, so the bootstrap leaves it alone.
//!
//! **The runtime.** [`arm_runtime`] runs timer group zero's T0 on the
//! crystal and timer group one from its reset, stops both main watchdogs
//! and arms the RTC watchdog with [`RUNTIME_HOLD`], in the stages that a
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

pub use oer_ip_espressif_timg_block::MainWatchdog;
use oer_portable_machine_mmio::Placement;
use oer_portable_time_values::Duration;
pub use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{
    TimerGroup0Clock, TimerGroup1Clock, TimerGroup1Running,
};
pub use oer_soc_espressif_esp32s31_ip_lp_wdt_block::{
    ArmedRtcWatchdog, RtcWatchdog, SlowTicks, Stage0Hold, Stage1Hold, SuperWatchdog,
};
use oer_soc_espressif_esp32s31_ip_lp_wdt_block::{Stage0, Stage1, StageAction};
use oer_soc_espressif_family_boot::slow_clock::Hertz;

#[cfg(test)]
mod tests;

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
    /// Stage 0 resets the HP system, which keeps where each hart stood for
    /// the ROM to say and leaves the console on its line. It leaves the PMU
    /// too: a boot hart that is held there does not start, so stage 1 resets
    /// the RTC domain [`NEXT_HOLD`] after it. A start that runs arms the
    /// watchdog anew before that.
    ///
    /// SOURCE: the register evidence `HW_S31_WATCHDOG_TWO_STAGES_20261224`
    /// and `HW_S31_SAVED_PC_OUTLIVES_A_SYSTEM_RESET_20261224`.
    SystemThenRtc,
    /// Stage 0 resets the RTC domain, and where the program hung is lost.
    Rtc,
}

impl HangReset {
    /// That of the `start`-th start in a row without a well one, from 1. The
    /// first asks for the narrow reset. One after it asks for the wide one,
    /// since the narrow one may be what the row does not end by: a hang that
    /// comes of the PMU's or the modem's state would come again at each
    /// start, each of which arms the watchdog anew before stage 1.
    pub const fn of_start(start: u32) -> Self {
        if start > 1 {
            Self::Rtc
        } else {
            Self::SystemThenRtc
        }
    }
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

/// The RTC slow clock the RTC watchdog counts, at reset the internal RC
/// oscillator, at the vendor's approximate rate.
///
/// SOURCE: ESP-IDF 4d80c1b2 `components/soc/esp32s31/include/soc/clk_tree_defs.h:52,101-104`
/// (`SOC_CLK_RC_SLOW_FREQ_APPROX` 136 kHz, the default `RTC_SLOW_CLK`
/// source).
const RTC_SLOW_CLOCK: Hertz = match Hertz::new(136_000) {
    Some(rate) => rate,
    None => panic!("the slow clock runs"),
};

/// Stage 0's hold for [`RTC_WATCHDOG_BUDGET`] at [`RTC_SLOW_CLOCK`]: the
/// runtime's.
pub const RUNTIME_HOLD: Stage0Hold = match stage0_hold(RTC_SLOW_CLOCK, RTC_WATCHDOG_BUDGET) {
    Some(hold) => hold,
    None => panic!("the word carries the budget"),
};

/// How long after stage 0's reset the RTC domain's follows, on a chip that
/// did not start by then. One that starts arms the watchdog anew well inside
/// a second, so this is only waited out by one that cannot.
///
/// SOURCE: the register evidence `HW_S31_WATCHDOG_TWO_STAGES_20261224`.
pub const NEXT_BUDGET: Duration = Duration::from_millis(4_000);

/// Stage 1's hold for [`NEXT_BUDGET`] at [`RTC_SLOW_CLOCK`]. The hardware
/// does not double it as it does stage 0's.
pub const NEXT_HOLD: Stage1Hold = match ticks(RTC_SLOW_CLOCK, NEXT_BUDGET) {
    Some(ticks) => match Stage1Hold::of(ticks) {
        Some(hold) => hold,
        None => panic!("the word carries the budget"),
    },
    None => panic!("the budget has a count of ticks"),
};

const MICROS_PER_SECOND: u64 = 1_000_000;

/// Stage 0's hold for a reset `timeout` after the last feed, counted on a
/// slow clock measured at `rate`: the timeout's ticks, rounded up. On a chip
/// whose eFuse selects the longer delay the reset follows twice the
/// timeout ([`Stage0Hold`]). `None` when the word cannot carry it.
pub const fn stage0_hold(rate: Hertz, timeout: Duration) -> Option<Stage0Hold> {
    match ticks(rate, timeout) {
        Some(ticks) => Stage0Hold::of(ticks),
        None => None,
    }
}

/// The ticks of `timeout` on a slow clock at `rate`, rounded up; `None`
/// where they pass what any hold's word carries.
const fn ticks(rate: Hertz, timeout: Duration) -> Option<SlowTicks> {
    // A product past 64 bits is past the word's 33 bits of ticks too.
    let Some(product) = timeout.as_micros().checked_mul(rate.get() as u64) else {
        return None;
    };
    let Some(rounded) = product.checked_add(MICROS_PER_SECOND - 1) else {
        return None;
    };
    match rounded.checked_div(MICROS_PER_SECOND) {
        Some(ticks) => Some(SlowTicks::new(ticks)),
        None => None,
    }
}

/// The bootstrap's watchdogs, timer group zero's main watchdog `M` stopped
/// and the super watchdog `S` fed by the hardware: the RTC watchdog `R` as
/// the loader left it after [`take_over`], armed by the bootstrap after
/// [`arm`](Self::arm).
#[must_use = "the RTC watchdog stays armed until the boot hands off"]
pub struct BootWatchdogs<M, R, S> {
    main0: M,
    rtc: R,
    super_watchdog: S,
}

/// Take the watchdogs over at the bootstrap's start: the super watchdog fed
/// by the hardware, then timer group zero's main watchdog stopped; the RTC
/// watchdog left as found.
pub fn take_over<P: Placement, Q: Placement, R: Placement>(
    mut main0: MainWatchdog<P>,
    rtc: RtcWatchdog<Q>,
    mut super_watchdog: SuperWatchdog<R>,
) -> BootWatchdogs<MainWatchdog<P>, RtcWatchdog<Q>, SuperWatchdog<R>> {
    super_watchdog.feed_automatically();
    main0.stop();
    BootWatchdogs {
        main0,
        rtc,
        super_watchdog,
    }
}

impl<P: Placement, Q: Placement, R: Placement>
    BootWatchdogs<MainWatchdog<P>, RtcWatchdog<Q>, SuperWatchdog<R>>
{
    /// Arm the RTC watchdog as the bootstrap's own backstop, `hold` from
    /// now: stage 0 resets the RTC domain, flash boot protection off. It
    /// replaces the loader's arming, its set-up: the hold comes from a rate
    /// the bootstrap measures, so it is written whatever the loader left.
    pub fn arm(
        self,
        hold: Stage0Hold,
    ) -> BootWatchdogs<MainWatchdog<P>, ArmedRtcWatchdog<Q>, SuperWatchdog<R>> {
        let Self {
            main0,
            rtc,
            super_watchdog,
        } = self;
        BootWatchdogs {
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

impl<P: Placement, Q: Placement, R: Placement>
    BootWatchdogs<MainWatchdog<P>, ArmedRtcWatchdog<Q>, SuperWatchdog<R>>
{
    /// Disarm the RTC watchdog, the boot's last write before the jump to
    /// stage two, which takes the watchdogs over from the reset's claim.
    pub fn hand_off(self) {
        let Self {
            main0,
            rtc,
            super_watchdog,
        } = self;
        drop((main0, rtc.disarm(), super_watchdog));
    }
}

/// Arm the runtime's watchdogs: timer group zero's T0 on the crystal, timer
/// group one run from its reset, both main watchdogs stopped (after the
/// reset, which restores the flash boot protection), then the RTC watchdog
/// armed with [`RUNTIME_HOLD`] in the stages of `hang`. Timer group one's
/// word comes back running, and the RTC watchdog armed.
pub fn arm_runtime<A: Placement, B: Placement, C: Placement, D: Placement, E: Placement>(
    group0: &mut TimerGroup0Clock<A>,
    group1: TimerGroup1Clock<B>,
    main0: &mut MainWatchdog<C>,
    main1: &mut MainWatchdog<D>,
    rtc: RtcWatchdog<E>,
    hang: HangReset,
) -> (TimerGroup1Running<B>, ArmedRtcWatchdog<E>) {
    group0.start_timer0_clock();
    let group1 = group1.run_from_reset();
    main0.stop();
    main1.stop();
    (group1, arm(rtc, hang))
}

/// Arm `rtc` for the runtime in the stages of `hang`.
fn arm<P: Placement>(rtc: RtcWatchdog<P>, hang: HangReset) -> ArmedRtcWatchdog<P> {
    let (action, second) = match hang {
        HangReset::SystemThenRtc => (
            StageAction::ResetSystem,
            Some(Stage1 {
                hold: NEXT_HOLD,
                action: WIDEST,
            }),
        ),
        HangReset::Rtc => (WIDEST, None),
    };
    rtc.arm(
        Stage0 {
            hold: RUNTIME_HOLD,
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
