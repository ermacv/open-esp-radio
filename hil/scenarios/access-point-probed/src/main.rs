//! An access point of ours that others ask for. See the README.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_access_point::asked_for("access-point-probed")
}
