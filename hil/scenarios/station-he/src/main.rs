//! The scenario of `hil-station-he`: which networks it joins with HE, and what it says there. See the README.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_station::he()
}
