//! The baseband's clock gate beside the front end's.
//!
//! Platform clock/reset and power policy stay in the integration layer.

#![forbid(unsafe_code)]

use crate::radio::phy::registers::{ClockRegisters, PhyPlacement};
use oer_ip_espressif_wifi_bb_block::registers as wifi_bb;

/// Open the baseband's undocumented clock gate.
///
/// SOURCE: ROM_REV0_PHY_OPEN_FE_BB_CLK, the third operation of the complete ROM body, after the
/// front end's two.
pub fn open_baseband<P: PhyPlacement>(clock: &mut ClockRegisters<P>) {
    clock.wifi_bb.write_word_0c80_opaque(|w| {
        w.set_state(wifi_bb::word_0c80_opaque::State::Open);
    });
}

/// Close the baseband's clock gate.
///
/// SOURCE: BLOB_LIBPHY_PHY_CLOSE_FE_BB_CLK, whose first two operations are the front end's.
pub fn close_baseband<P: PhyPlacement>(clock: &mut ClockRegisters<P>) {
    clock.wifi_bb.write_word_0c80_opaque(|w| {
        w.set_state(wifi_bb::word_0c80_opaque::State::Closed);
    });
}
