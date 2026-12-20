//! The chip's watchdogs: both timer groups' main watchdogs, the RTC
//! watchdog and the super watchdog, owned from the reset root's
//! `WatchdogPeripherals`.
//!
//! The bootstrap takes the RTC, super and timer group 0's main watchdogs
//! over from the bootloader (`oer_chips_family_boot::watchdog`) and disables
//! the RTC watchdog right before its jump; stage two owns all four
//! through the family adoption driver, which arms the RTC backstop: stage 0 resets the chip
//! [`RTC_WATCHDOG_BUDGET_MS`] after the last feed. The image's executor
//! feeds it from a task ([`ArmedRtcWatchdog::feed_every`] every
//! [`RTC_WATCHDOG_FEED_PERIOD_MS`]), and a fatal path that cannot prepare
//! the chip's reset (`cores::AwaitWatchdog`) waits for it. Timer group 1's
//! main watchdog serves the system deadline.

mod registers;
pub use oer_chips_family_drivers_watchdog::{
    ArmedRtcWatchdog, MainSession, MainWatchdog, MicrosecondTick, Microseconds, RtcWatchdog,
    StoppedMainWatchdog, SuperWatchdog,
    policy::{DeadlineBudget, DeadlineError},
};
pub use registers::{Mwdt0Registers, Mwdt1Registers, RwdtRegisters, SwdRegisters};

use oer_chips_esp32s31_pac::ownership::WatchdogPeripherals;

/// The main watchdogs' microsecond tick on the chip's 40 MHz XTAL, their
/// clock source.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/soc/esp32s31/include/soc/clk_tree_defs.h:125-127`
/// (the chip's XTAL is 40 MHz) and
/// `components/esp_hal_wdt/esp32s31/include/hal/mwdt_ll.h:273-283`
/// (`mwdt_ll_set_clock_source`: XTAL).
pub const MAIN_WATCHDOG_TICK: MicrosecondTick = match MicrosecondTick::from_source_hz(40_000_000) {
    Some(tick) => tick,
    None => panic!("40 MHz is a whole number of megahertz"),
};

/// Stage two's RTC watchdog budget: the reset follows this long after the
/// last feed. It is the ESP-IDF bootloader's default backstop, the one the
/// bootstrap's boot waits run under.
///
/// SOURCE: ESP-IDF 4d80c1b2 `components/bootloader/Kconfig.projbuild:311-315`
/// (`CONFIG_BOOTLOADER_WDT_TIME_MS`, 9000 by default).
pub const RTC_WATCHDOG_BUDGET_MS: u32 = 9_000;

/// How often the executor's task feeds the RTC watchdog: well inside its
/// budget, so a late poll of a few seconds still feeds in time.
pub const RTC_WATCHDOG_FEED_PERIOD_MS: u32 = 1_000;

/// The RTC slow clock the RTC watchdog counts, at reset the internal RC
/// oscillator.
///
/// SOURCE: ESP-IDF 4d80c1b2 `components/soc/esp32s31/include/soc/clk_tree_defs.h:52,101-104`
/// (`SOC_CLK_RC_SLOW_FREQ_APPROX` 136 kHz, the default `RTC_SLOW_CLK`
/// source).
const RTC_SLOW_CLOCK_HZ: u32 = 136_000;

/// Stage 0's hold word for [`RTC_WATCHDOG_BUDGET_MS`]: the budget's slow
/// clock ticks shifted right by one. The hardware counts the word shifted
/// back by one plus the eFuse `WDT_DELAY_SEL` bit, so the reset follows the
/// budget, or twice it on a chip whose eFuse selects the longer delay.
///
/// SOURCE: ESP-IDF 4d80c1b2 `rwdt_ll.h:117-123` (`config1 = timeout_ticks
/// >> (1 + EFUSE_WDT_DELAY_SEL)`) and `efuse_reg.h:650-659`
/// (`EFUSE_WDT_DELAY_SEL`, one bit).
pub const RTC_WATCHDOG_STAGE0_HOLD: u32 =
    ((RTC_WATCHDOG_BUDGET_MS as u64 * RTC_SLOW_CLOCK_HZ as u64 / 1_000) >> 1) as u32;

const MICROS_PER_SECOND: u128 = 1_000_000;

/// Stage 0's hold word for a reset `timeout` after the last feed, counted
/// on a slow clock measured at `rate`: the timeout's ticks, rounded up,
/// shifted right by one, as [`RTC_WATCHDOG_STAGE0_HOLD`] makes its word. On
/// a chip whose eFuse selects the longer delay the reset follows twice the
/// timeout. `None` when the word cannot carry it.
///
/// SOURCE: ESP-IDF 4d80c1b2 `rwdt_ll.h:117-123` and `efuse_reg.h:650-659`,
/// as for [`RTC_WATCHDOG_STAGE0_HOLD`].
pub fn rtc_watchdog_stage0_hold(
    rate: oer_chips_family_boot::slow_clock::Hertz,
    timeout: oer_portable_time::Duration,
) -> Option<u32> {
    // A timeout of u64 microseconds times a u32 rate fits 128 bits, and
    // adding less than a million to it cannot overflow them.
    let product = u128::from(timeout.as_micros()).wrapping_mul(u128::from(rate.get()));
    let ticks = product
        .wrapping_add(MICROS_PER_SECOND - 1)
        .checked_div(MICROS_PER_SECOND)?;
    u32::try_from(ticks >> 1).ok()
}

/// The watchdogs' register owners, split from the root's partition.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct WatchdogRegisters {
    /// Timer group 0's main watchdog and its clock and reset word.
    pub main0: Mwdt0Registers,
    /// Timer group 1's main watchdog and its clock and reset word.
    pub main1: Mwdt1Registers,
    /// The RTC watchdog.
    pub rtc: RwdtRegisters,
    /// The super watchdog.
    pub super_watchdog: SwdRegisters,
}

impl WatchdogRegisters {
    /// Split the root's watchdog partition.
    pub(crate) fn new(peripherals: WatchdogPeripherals) -> Self {
        let WatchdogPeripherals {
            timg0_wdt,
            timg1_wdt,
            hp_sys_clkrst_timg0,
            hp_sys_clkrst_timg1,
            lp_wdt,
            lp_wdt_swd,
        } = peripherals;
        Self {
            main0: Mwdt0Registers::new(timg0_wdt, hp_sys_clkrst_timg0),
            main1: Mwdt1Registers::new(timg1_wdt, hp_sys_clkrst_timg1),
            rtc: RwdtRegisters::new(lp_wdt),
            super_watchdog: SwdRegisters::new(lp_wdt_swd),
        }
    }
}

/// The system deadline on timer group 1's main watchdog, measured on `C`.
pub type DeadlineWatchdog<C> =
    oer_chips_family_drivers_watchdog::deadline::DeadlineWatchdog<Mwdt1Registers, C>;

/// An armed system deadline on timer group 1's main watchdog.
pub type DeadlineLease<C> =
    oer_chips_family_drivers_watchdog::deadline::DeadlineLease<Mwdt1Registers, C>;

#[cfg(test)]
mod hold_tests {
    use oer_chips_family_boot::slow_clock::Hertz;
    use oer_portable_time::Duration;

    use super::{RTC_WATCHDOG_STAGE0_HOLD, rtc_watchdog_stage0_hold};

    fn rate(hz: u32) -> Hertz {
        Hertz::new(hz).expect("a rate")
    }

    #[test]
    fn the_hold_is_the_timeout_s_ticks_at_the_measured_rate_halved() {
        // s31-a's RC_SLOW: nine seconds are 1 365 795 ticks of 151 755 Hz.
        assert_eq!(
            rtc_watchdog_stage0_hold(rate(151_755), Duration::from_secs(9)),
            Some(1_365_795 >> 1)
        );
        // At the vendor's approximate rate it is the runtime's constant.
        assert_eq!(
            rtc_watchdog_stage0_hold(rate(136_000), Duration::from_secs(9)),
            Some(RTC_WATCHDOG_STAGE0_HOLD)
        );
        // A part of a tick rounds up: the reset never comes early.
        assert_eq!(
            rtc_watchdog_stage0_hold(rate(3), Duration::from_micros(1_000_000 / 3 * 4 + 1)),
            Some(5 >> 1)
        );
    }

    #[test]
    fn a_hold_the_word_cannot_carry_is_refused() {
        assert_eq!(
            rtc_watchdog_stage0_hold(rate(u32::MAX), Duration::from_secs(9)),
            None
        );
    }
}
