//! S31 profiles and cold-start platform binding, separate from HAL atoms.
#![forbid(unsafe_code)]
use oer_chips_esp32s31_hal::system::boot::{BROWNOUT_THRESHOLD, BrownoutLevel, LpFastSource};
use oer_chips_family_boot::{
    drivers::{brownout, clock, entropy},
    wait::BootWait,
};
use oer_portable_bounded::bits::U32;
use oer_portable_time::Duration;

include!(concat!(env!("OUT_DIR"), "/lp-fast-source.rs"));

/// SOURCE: ESP-IDF 4d59230d `rtc_clk.c:122-126`, `soc/rtc.h:56`:
/// `SOC_DELAY_RTC_FAST_CLK_SWITCH`, 3 µs after the selector write.
pub const LP_FAST: clock::LpFastProfile<LpFastSource> = clock::LpFastProfile {
    source: LP_FAST_SOURCE,
    settle: const {
        match BootWait::new("lp-fast-switch", Duration::from_micros(3)) {
            Ok(wait) => wait,
            Err(_) => panic!("nonzero LP-fast settle"),
        }
    },
};

/// SOURCE: ESP-IDF 4d59230d `brownout.c`, `brownout_hal.c`,
/// `esp32s31/brownout_ll.h`, `esp32s31/Kconfig.power`: mode 0 hardware
/// system reset, flash/RF power-down, waits 2/0x3ff, threshold level 7.
/// The 1 ms bound is ours and bounds each of the threshold write's four
/// waits, under the boot's deadline; the vendor's `regi2c_write_mask` waits
/// without a bound.
pub const BROWNOUT: brownout::Profile<U32<10>, BrownoutLevel> = brownout::Profile {
    settings: brownout::Settings {
        interrupt_wait: U32::constant::<2>(),
        reset_wait: U32::constant::<0x3ff>(),
        close_flash: true,
        power_down_rf: true,
        reset_enabled: true,
        system_reset: true,
    },
    threshold: const {
        match BROWNOUT_THRESHOLD.place(7) {
            Some(level) => level,
            None => panic!("level 7 fits the threshold field"),
        }
    },
    threshold_wait: const {
        match BootWait::new("bod-threshold", Duration::from_millis(1)) {
            Ok(wait) => wait,
            Err(_) => panic!("nonzero threshold bound"),
        }
    },
};

/// SOURCE: ESP-IDF 4d80c1b2 `hal/esp32s31/include/hal/rng_ll.h:163-178`:
/// noise source/position 0x10, repetition/adaptive cutoffs 0x1f/0x12,
/// 1024 startup health-test samples.
pub const ENTROPY: entropy::Profile<U32<5>, U32<9>> = entropy::Profile {
    noise_source: U32::constant::<0x10>(),
    noise_position: U32::constant::<0x10>(),
    repetition_cutoff: U32::constant::<0x1f>(),
    adaptive_cutoff: U32::constant::<0x12>(),
    startup_samples: 1024,
};

const _: () = {
    if !oer_chips_esp32s31_hal::system::boot::BOOT_BUDGET.admits(LP_FAST.settle)
        || !oer_chips_esp32s31_hal::system::boot::BOOT_BUDGET.admits(BROWNOUT.threshold_wait)
    {
        panic!("the unchanged L3 waits fit the unchanged boot budget");
    }
};

/// How the threshold's write ends when it does not: the byte and the
/// window's exhaustion.
pub type BrownoutFault = oer_chips_esp32s31_hal::peripherals::analog_bus::Fault<
    oer_chips_family_boot::wait::WaitFailure,
>;

/// Lend the detector and its analog bus together, using the chip profile.
pub fn apply_brownout<C: oer_portable_clock::Clock + ?Sized>(
    owner: &mut oer_chips_esp32s31_hal::system::boot::Brownout,
    deadline: &oer_chips_family_boot::wait::BootDeadline<'_, C>,
) -> Result<(), brownout::BrownoutFailure<BrownoutFault>> {
    let (registers, mut bus) = owner.parts();
    brownout::apply(registers, &mut bus, &BROWNOUT, deadline)
}

#[cfg(target_arch = "riscv32")]
mod startup;
#[cfg(target_arch = "riscv32")]
pub use startup::S31;
