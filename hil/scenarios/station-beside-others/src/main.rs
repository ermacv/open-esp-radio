//! The scenario of `hil-station-two-harts` on a channel that two other boards hold. See the README.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_station::beside_others()
}
