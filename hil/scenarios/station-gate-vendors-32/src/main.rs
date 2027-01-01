//! What the vendor's station carries over the rows of the gate, with our windows of 32 frames. See the README.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_station::gate_of_the_vendors(
        "station-gate-vendors-32",
        "hil-station-two-harts",
        "wifi-speed-32-peer",
    )
}
