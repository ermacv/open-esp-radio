//! The scenario of `hil-station`: a station whose network has the radio's hart. See the README.
#![forbid(unsafe_code)]

use oer_hil_scenarios_station::{BothWays, main as cases};

fn main() -> oer_hil_host_harness::Main {
    cases("station", "hil-station", BothWays::Told)
}
