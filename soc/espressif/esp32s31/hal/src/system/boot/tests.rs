use oer_portable_time_values::Duration;
use oer_portable_values_counter::Hertz;

use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{ClockRates, MAX_MEM, MemDivider};

use super::{BOOT_BUDGET, BOOTLOADER_RTC_WATCHDOG, CpuProfile, CpuRoot, FLASH_TIMING_CANDIDATES};

#[test]
fn the_default_profile_is_the_fast_one() {
    assert_eq!(CpuProfile::DEFAULT, CpuProfile::Mhz320);
}

#[test]
fn the_slow_profile_runs_the_cpu_at_160_mhz_from_the_cpll() {
    let profile = CpuProfile::Mhz160.clock();
    assert_eq!(profile.root, CpuRoot::Cpll);
    assert_eq!(
        profile.rates,
        ClockRates {
            cpu: Hertz::constant::<160_000_000>(),
            mem: Hertz::constant::<160_000_000>(),
            sys: Hertz::constant::<80_000_000>(),
            apb: Hertz::constant::<40_000_000>(),
        }
    );
}

#[test]
fn the_fast_profile_runs_the_cpu_at_320_mhz_and_halves_the_memory_clock_to_its_limit() {
    let profile = CpuProfile::Mhz320.clock();
    assert_eq!(profile.dividers.mem, MemDivider::Half);
    assert_eq!(profile.rates.cpu, Hertz::constant::<320_000_000>());
    assert_eq!(profile.rates.mem, MAX_MEM);
    assert_eq!(profile.rates.sys, Hertz::constant::<106_666_666>());
    assert_eq!(profile.rates.apb, Hertz::constant::<53_333_333>());
}

#[test]
fn both_profiles_share_the_cpll_so_switching_never_recalibrates_it() {
    assert_eq!(
        CpuProfile::Mhz160.clock().pll,
        CpuProfile::Mhz320.clock().pll
    );
}

#[test]
fn the_boot_leaves_the_bootloader_most_of_its_rtc_watchdog() {
    let left = BOOTLOADER_RTC_WATCHDOG.saturating_sub(BOOT_BUDGET.duration());
    assert!(left >= Duration::from_secs(5), "{left:?}");
}

#[test]
fn the_sweep_has_a_candidate_per_mask_bit() {
    assert!(FLASH_TIMING_CANDIDATES.len() <= 16);
    assert_eq!(FLASH_TIMING_CANDIDATES[1].extra_dummy.get(), 0);
}
