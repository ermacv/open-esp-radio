use oer_soc_espressif_esp32s31_drivers_cache::LinesRefused;
use oer_soc_espressif_esp32s31_drivers_cpu_clock::CpuClockFailure;
use oer_soc_espressif_family_boot::{BootFailure, CacheFailure, ClockFailure, wait::WaitFailure};

use super::{cpu_clock_failure, lines_refused, uses_second_core};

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
