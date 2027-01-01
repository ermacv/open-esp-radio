//! Stations of ours on an access point of ours. See the README.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_access_point::of_our_stations("access-point-own-stations")
}
