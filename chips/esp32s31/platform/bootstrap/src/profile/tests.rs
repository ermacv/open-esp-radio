use oer_chips_esp32s31_drivers_cpu_clock::CpuClockFailure;
use oer_chips_family_boot::{BootFailure, ClockFailure, wait::WaitFailure};

use super::cpu_clock_failure;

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
