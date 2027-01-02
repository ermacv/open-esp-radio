//! Two boards of one image in one network, which want one name. See the README.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_station::names_two()
}
