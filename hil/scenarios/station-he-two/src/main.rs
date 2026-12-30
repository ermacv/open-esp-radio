//! What the router sends two boards with `hil-station-he` at once. See the README.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_station::he_two()
}
