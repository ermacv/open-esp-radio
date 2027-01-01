//! The scenario of `hil-access-point`, whose network has the radio's hart. See the README.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_access_point::main("access-point", "hil-access-point")
}
