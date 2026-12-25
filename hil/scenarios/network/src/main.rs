//! The HIL network scenario's program: the board runs `hil-network`, whose
//! network has this program on the other end of its Ethernet wire.
#![forbid(unsafe_code)]

fn main() -> oer_hil_host_harness::Main {
    oer_hil_scenarios_network::board::main("network", "hil-network")
}
