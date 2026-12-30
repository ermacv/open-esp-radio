//! What `hil-station-he` receives beside the vendor's receiver on the same board. See the README.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_station::he_by_turns()
}
