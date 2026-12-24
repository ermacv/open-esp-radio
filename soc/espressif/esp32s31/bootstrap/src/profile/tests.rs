use oer_soc_espressif_esp32s31_drivers_cache::LinesRefused;
use oer_soc_espressif_esp32s31_drivers_cpu_clock::CpuClockFailure;
use oer_soc_espressif_family_boot::{BootFailure, CacheFailure, ClockFailure, wait::WaitFailure};

use super::{MeasuredSupply, PSRAM, cpu_clock_failure, lines_refused, psram_of, uses_second_core};

#[test]
fn the_bootstrap_reports_each_cpu_clock_failure_as_its_own() {
    assert_eq!(
        cpu_clock_failure(CpuClockFailure::Readback),
        BootFailure::Clock(ClockFailure::Readback)
    );
    let timed_out = WaitFailure::TimedOut("clock-update");
    assert_eq!(
        cpu_clock_failure(CpuClockFailure::Wait(timed_out)),
        BootFailure::Wait(timed_out)
    );
}

#[test]
fn a_range_the_caches_refuse_is_the_boot_s_failure_by_its_reason() {
    for (refused, failure) in [
        (LinesRefused::Empty, CacheFailure::EmptyRange),
        (LinesRefused::Overflow, CacheFailure::RangeOverflow),
        (LinesRefused::TooLarge, CacheFailure::RangeTooLarge),
    ] {
        assert_eq!(lines_refused(refused), BootFailure::Cache(failure));
    }
}

#[test]
fn the_second_core_s_bus_is_opened_for_a_runtime_that_uses_it_alone() {
    for (harts, used) in [(0b00, false), (0b01, false), (0b10, true), (0b11, true)] {
        assert_eq!(uses_second_core(harts), used, "{harts:#b}");
    }
}

#[test]
fn the_psram_is_supplied_as_the_chip_was_measured_and_by_the_computed_level_where_it_was_not() {
    use oer_portable_values_bounded::bits::U32;
    assert_eq!(psram_of(None), PSRAM);
    let measured = psram_of(Some(MeasuredSupply {
        reference: U32::constant::<7>(),
        multiplier: U32::constant::<4>(),
    }));
    let level = measured.supply();
    assert_eq!((level.dref.get(), level.mul.get()), (7, 4));
    assert_eq!(
        measured,
        PSRAM.with_supply(level),
        "nothing else of the profile changes"
    );
}
