use oer_soc_espressif_esp32s31_drivers_cache::LinesRefused;
use oer_soc_espressif_esp32s31_drivers_cpu_clock::CpuClockFailure;
use oer_soc_espressif_family_boot::{BootFailure, CacheFailure, ClockFailure, wait::WaitFailure};

use super::{
    MeasuredSupply, PSRAM, cpu_clock_failure, lines_refused, psram_supply, uses_second_core,
};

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
fn the_psram_is_supplied_as_the_chip_was_measured_within_its_range_and_as_computed_past_it() {
    use oer_portable_values_bounded::bits::U32;
    use oer_soc_espressif_esp32s31_knowledge::supply::Microvolts;
    use oer_soc_espressif_family_boot::psram::{SupplyCodes, SupplyTaken};
    let computed = PSRAM.supply();
    assert_eq!(computed.voltage(), Microvolts::from_millivolts(1800));
    assert_eq!(psram_supply(None), (computed, SupplyTaken::Computed));
    let measured = |reference, multiplier| {
        psram_supply(Some(MeasuredSupply {
            reference: U32::new(reference).unwrap(),
            multiplier: U32::new(multiplier).unwrap(),
        }))
    };
    let codes = |reference, multiplier| SupplyCodes {
        reference,
        multiplier,
    };
    // The codes of two boards, then the pairs nearest to each end of 1.62 to 1.98 V.
    for (reference, multiplier, millivolts) in
        [(7, 4, 1_700), (3, 6, 1_625), (12, 1, 1_625), (12, 2, 1_950)]
    {
        let (level, taken) = measured(u32::from(reference), u32::from(multiplier));
        assert_eq!(taken, SupplyTaken::Measured(codes(reference, multiplier)));
        assert_eq!(
            (level.dref.get(), level.mul.get()),
            (u32::from(reference), u32::from(multiplier))
        );
        assert_eq!(level.voltage(), Microvolts::from_millivolts(millivolts));
    }
    // The next pair past each end, 1.60 and 2.00 V, and the least and the greatest there are.
    for (reference, multiplier) in [(6, 4), (6, 6), (9, 4), (1, 1), (15, 7)] {
        assert_eq!(
            measured(u32::from(reference), u32::from(multiplier)),
            (computed, SupplyTaken::Refused(codes(reference, multiplier)))
        );
    }
}
