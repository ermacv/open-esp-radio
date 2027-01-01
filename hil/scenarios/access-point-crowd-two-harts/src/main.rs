//! An access point of ours with as many clients as it has places for, its network on hart 1. See the README.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_access_point::of_a_crowd_by_he(
        "access-point-crowd-two-harts",
        "hil-access-point-two-harts",
        &[("dut", &[])],
    )
}
