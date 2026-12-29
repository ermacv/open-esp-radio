//! The scenario of `hil-station`: a station whose network has the radio's hart. See the README.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_station::main_with_small("station", "hil-station")
}
