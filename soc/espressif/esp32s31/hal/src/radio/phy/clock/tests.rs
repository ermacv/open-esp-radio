//! The clock gates' entries the PHY calls, on the journal of register
//! accesses, each against the PAC's accessors with literal values on a
//! second journal, over memory of no bits and of every bit set.

use oer_ip_espressif_wifi_bb_block::registers as wifi_bb;
use oer_soc_espressif_esp32s31_pac::modem_syscon::wifi_bb_cfg::WifiEnable;

use crate::{
    phy_blocks_mut,
    radio::phy::on_journal::{quiet, same_accesses},
};

#[test]
fn the_rf_baseband_control_clears_the_wifi_enable() {
    for fill in [0, u32::MAX] {
        same_accesses(
            quiet,
            fill,
            |hardware| {
                super::clear_rf_baseband_control(hardware);
            },
            |hardware| {
                phy_blocks_mut(hardware)
                    .modem_syscon_radio
                    .set_wifi(WifiEnable::Disabled);
            },
        );
    }
}

#[test]
fn the_baseband_s_gate_opens_and_closes_with_a_whole_word() {
    // SOURCE: ROM_REV0_PHY_OPEN_FE_BB_CLK, BLOB_LIBPHY_PHY_CLOSE_FE_BB_CLK.
    for fill in [0, u32::MAX] {
        same_accesses(
            quiet,
            fill,
            |hardware| {
                super::open_baseband(hardware);
                super::close_baseband(hardware);
            },
            |hardware| {
                let clock = &mut phy_blocks_mut(hardware).phy_clock_oracle;
                for state in [
                    wifi_bb::word_0c80_opaque::State::Open,
                    wifi_bb::word_0c80_opaque::State::Closed,
                ] {
                    clock.wifi_bb.write_word_0c80_opaque(|w| {
                        w.set_state(state);
                    });
                }
            },
        );
    }
}
