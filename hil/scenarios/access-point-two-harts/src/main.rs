//! The scenario of `hil-access-point-two-harts`, whose network runs on hart 1 and its radio on hart 0: the same cases, and what goes
//! by HE, which this image has.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_access_point::of_he("access-point-two-harts", "hil-access-point-two-harts")
}
