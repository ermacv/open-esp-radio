//! The gate of speed at 20 MHz of HE, for the station on one hart. See the README.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_station::gate_of_he("station-gate-he", "hil-station-he")
}
