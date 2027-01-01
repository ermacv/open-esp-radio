//! The scenario of the probe `esp32s31-station-fails`: a radio that stops by itself says why, and its station comes back.
//! See the README.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_station::fails()
}
