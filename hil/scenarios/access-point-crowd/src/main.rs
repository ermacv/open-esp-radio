//! An access point of ours with as many clients as it has places for. See the README.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_access_point::of_a_crowd(
        "access-point-crowd",
        "hil-access-point",
        &[("dut", &["speed"])],
    )
}
