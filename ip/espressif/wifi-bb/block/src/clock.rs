//! The baseband's own clock gate, which stands beside the front end's.

use oer_portable_machine_mmio::Placement;

use crate::registers::{Clock, word_0c80_opaque::State};

impl<P: Placement> Clock<P> {
    /// Open the gate, a whole word.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_OPEN_FE_BB_CLK, the third operation of the complete ROM body,
    /// after the front end's two.
    pub fn open(&mut self) {
        self.write_word_0c80_opaque(|w| {
            w.set_state(State::Open);
        });
    }

    /// Close the gate, a whole word.
    ///
    /// SOURCE(esp32s31): BLOB_LIBPHY_PHY_CLOSE_FE_BB_CLK, whose first two operations are the front
    /// end's.
    pub fn close(&mut self) {
        self.write_word_0c80_opaque(|w| {
            w.set_state(State::Closed);
        });
    }
}
