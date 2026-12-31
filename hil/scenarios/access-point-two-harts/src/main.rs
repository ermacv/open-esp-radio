//! The scenario of `hil-access-point-two-harts`, whose network runs on hart 1 and its radio on hart 0: the same cases.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_access_point::main("access-point-two-harts", "hil-access-point-two-harts")
}
