//! An access point of ours and the stand's phone. See the README.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_access_point::with_the_phone("access-point-phone", "hil-access-point")
}
