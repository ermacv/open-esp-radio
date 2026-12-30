//! What the router sends a board with `hil-station-he` and a phone at once. See the README.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_station::he_phone()
}
