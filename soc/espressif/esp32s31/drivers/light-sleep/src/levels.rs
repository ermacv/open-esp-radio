//! The levels that a deep sleep stands on beside the PSRAM's: each a guard, whose end takes it back.

use oer_portable_machine_mmio::Placement;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_drivers_cpu_clock::{
    self as cpu_clock, CpuClockDevices, CpuClockFailure,
};
use oer_soc_espressif_esp32s31_drivers_lp_clocks::fast::{self, LpFastClock, LpFastSource};
use oer_soc_espressif_esp32s31_hal::system::boot::{BOOT_BUDGET, CpuProfile};
use oer_soc_espressif_family_boot::wait::{BootDeadline, BootWait};

#[cfg(test)]
mod tests;

/// The LP system's fast clock on the fast RC oscillator; its end puts it on the crystal, where the start has it.
///
/// The power unit and the RTC watchdog work by this clock: on a crystal that the sleep switches off, nothing ends the
/// sleep.
///
/// SOURCE: HW_S31_DEEP_SLEEP_WAKES_20270102; ESP-IDF b30ad8ba
/// `components/esp_hw_support/port/esp32s31/Kconfig.rtc:36-55` (as this clock the crystal keeps powered in a sleep).
#[must_use = "the clock is on the oscillator for as long as its guard lives"]
pub struct RcFast<'k, P: Placement, K: Clock + ?Sized> {
    fast: LpFastClock<P>,
    clock: &'k K,
}

/// Longer than the 3 us that the vendor gives the switch.
///
/// SOURCE: ESP-IDF b30ad8ba `components/esp_hw_support/port/esp32s31/rtc_clk.c:137-141` (`SOC_DELAY_RTC_FAST_CLK_SWITCH`).
const SWITCH: BootWait = const {
    match BootWait::new("lp-fast-switch", Duration::from_micros(5)) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
};

impl<'k, P: Placement, K: Clock + ?Sized> RcFast<'k, P, K> {
    pub fn of(fast: LpFastClock<P>, clock: &'k K) -> Self {
        let mut level = Self { fast, clock };
        level.to(LpFastSource::RcFast);
        level
    }

    fn to(&mut self, source: LpFastSource) {
        let deadline = BootDeadline::start(self.clock, BOOT_BUDGET);
        let profile = fast::Profile {
            source,
            settle: SWITCH,
        };
        // The budget is far above the settle, which alone it has to hold.
        let _held = fast::select(&mut self.fast, &profile, &deadline);
    }
}

impl<P: Placement, K: Clock + ?Sized> Drop for RcFast<'_, P, K> {
    fn drop(&mut self) {
        self.to(LpFastSource::Xtal);
    }
}

/// The harts on the crystal, their PLL off; its end calibrates the PLL and puts them on it, by the bootstrap's own set-up.
#[must_use = "the harts are on the crystal for as long as its guard lives"]
pub struct OnCrystal<'a, K, P, Q, R, S, T, U>
where
    K: Clock + ?Sized,
    P: Placement,
    Q: Placement,
    R: Placement,
    S: Placement,
    T: Placement,
    U: Placement,
{
    /// What the level is made of, which a level inside it stands on too.
    pub devices: CpuClockDevices<'a, P, Q, R, S, T, U>,
    clock: &'a K,
}

impl<'a, K, P, Q, R, S, T, U> OnCrystal<'a, K, P, Q, R, S, T, U>
where
    K: Clock + ?Sized,
    P: Placement,
    Q: Placement,
    R: Placement,
    S: Placement,
    T: Placement,
    U: Placement,
{
    /// # Errors
    /// The harts did not get there; they are on their PLL.
    pub fn of(
        devices: CpuClockDevices<'a, P, Q, R, S, T, U>,
        clock: &'a K,
    ) -> Result<Self, CpuClockFailure> {
        let mut level = Self { devices, clock };
        let deadline = BootDeadline::start(clock, BOOT_BUDGET);
        cpu_clock::take_down(lent(&mut level.devices), cpu_clock::WAITS, &deadline)?;
        Ok(level)
    }
}

/// `devices` for one call.
const fn lent<'b, P, Q, R, S, T, U>(
    devices: &'b mut CpuClockDevices<'_, P, Q, R, S, T, U>,
) -> CpuClockDevices<'b, P, Q, R, S, T, U>
where
    P: Placement,
    Q: Placement,
    R: Placement,
    S: Placement,
    T: Placement,
    U: Placement,
{
    CpuClockDevices {
        clocks: devices.clocks,
        divider: devices.divider,
        gates: devices.gates,
        power: devices.power,
        active: devices.active,
        supply: devices.supply,
    }
}

impl<K, P, Q, R, S, T, U> Drop for OnCrystal<'_, K, P, Q, R, S, T, U>
where
    K: Clock + ?Sized,
    P: Placement,
    Q: Placement,
    R: Placement,
    S: Placement,
    T: Placement,
    U: Placement,
{
    fn drop(&mut self) {
        let profile = CpuProfile::DEFAULT.clock();
        // Without its PLL the program is nothing that could go on: the watchdog, which nobody feeds, ends the wait.
        loop {
            let deadline = BootDeadline::start(self.clock, BOOT_BUDGET);
            let back = cpu_clock::bring_up(
                lent(&mut self.devices),
                profile.root,
                profile.dividers,
                profile.pll,
                cpu_clock::WAITS,
                &deadline,
            );
            if back.is_ok() {
                return;
            }
        }
    }
}
