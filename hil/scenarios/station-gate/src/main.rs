//! The gate of speed at 40 MHz, for the station whose network runs on hart 1. See the README.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_station::gate("station-gate", "hil-station-two-harts")
}
