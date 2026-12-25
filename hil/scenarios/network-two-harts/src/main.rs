//! The HIL network scenario's program for `hil-network-two-harts`, whose network runs on
//! hart 1 and its console on hart 0: the same cases.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_network::board::main("network-two-harts", "hil-network-two-harts")
}
