//! The scenario of `hil-station-small`, whose radio has the least memory: the same cases.
#![forbid(unsafe_code)]

use oer_hil_scenarios_station::{BothWays, main as cases};

fn main() -> oer_hil_host_harness::Main {
    cases("station-small", "hil-station-small", BothWays::Told)
}
