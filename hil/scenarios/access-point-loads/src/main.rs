//! An access point of ours under load. See the README.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_access_point::under_load("access-point-loads", "hil-access-point")
}
