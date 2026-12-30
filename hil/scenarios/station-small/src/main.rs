//! The scenario of `hil-station-small`, whose radio has the least memory: the same cases.
#![forbid(unsafe_code)]

use oer_hil_scenarios_station::{At40, main as cases};

fn main() -> oer_hil_host_harness::Main {
    cases("station-small", "hil-station-small", At40::Told)
}
