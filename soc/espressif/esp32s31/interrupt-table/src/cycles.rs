//! What a network counts its work by.

use oer_protocols_network_runtime::{Reading, ReadingClock};

/// The cycle counter of the hart that reads it, as the clock of a network's counts.
/// It lies in the network's service, which stays on its hart.
pub struct Cycles;

impl ReadingClock for Cycles {
    fn reading(&mut self) -> Reading {
        Reading::new(oer_portable_machine_riscv::cycle64().count())
    }
}
