//! The scenario of `hil-station` that stands linked for longer than a word of microseconds lasts. See the README.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_station::by_night()
}
