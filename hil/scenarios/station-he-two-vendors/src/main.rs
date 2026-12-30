//! What the router sends two boards with the vendor's receiver at once. See the README.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_station::he_two_vendors()
}
