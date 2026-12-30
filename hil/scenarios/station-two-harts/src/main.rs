//! The scenario of `hil-station-two-harts`, whose network runs on hart 1 and its radio on hart 0: the same cases.
#![forbid(unsafe_code)]

use oer_hil_scenarios_station::{BothWays, main as cases};

fn main() -> oer_hil_host_harness::Main {
    cases(
        "station-two-harts",
        "hil-station-two-harts",
        BothWays::Judged,
    )
}
