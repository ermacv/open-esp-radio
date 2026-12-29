//! The scenario of `hil-station-small`, whose radio has the least memory: the same cases.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_station::main("station-small", "hil-station-small")
}
