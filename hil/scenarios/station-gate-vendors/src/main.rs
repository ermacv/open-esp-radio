//! What the vendor's station carries over the rows of the gate, with the settings of its own example. See the README.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_station::gate_of_the_vendors(
        "station-gate-vendors",
        "hil-station-two-harts",
        "wifi-speed-peer",
    )
}
