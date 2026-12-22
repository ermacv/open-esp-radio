//! The clock gates' entries the PHY calls, on the journal of register
//! accesses, each against the PAC's accessors with literal values on a
//! second journal, over memory of no bits and of every bit set.

use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::{fe, modem_syscon::wifi_bb_cfg::WifiEnable, wifi_bb};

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
                    .modify_wifi_bb_cfg(|w| {
                        w.set_wifi_enable(WifiEnable::Disabled);
                    });
            },
        );
    }
}

#[test]
fn the_front_end_s_clocks_close_with_two_whole_words_and_one_field() {
    // SOURCE: BLOB_LIBPHY_PHY_CLOSE_FE_BB_CLK: the first and
    // last words are stored whole.
    for fill in [0, u32::MAX] {
        same_accesses(
            quiet,
            fill,
            |hardware| {
                super::close_frontend_baseband(hardware);
            },
            |hardware| {
                let clock = &mut phy_blocks_mut(hardware).phy_clock_oracle;
                clock.fe.write_word_0400_opaque(|w| {
                    w.set_bits_0_2_opaque(U32::constant::<0x0>())
                        .set_bits_5_8_opaque(U32::constant::<0x0>());
                });
                clock.fe.modify_word_0800_opaque(|w| {
                    w.set_bits_0_1_opaque(fe::word_0800_opaque::Bits0_1Opaque::Closed);
                });
                clock.wifi_bb.write_word_0c80_opaque(|w| {
                    w.set_state(wifi_bb::word_0c80_opaque::State::Closed);
                });
            },
        );
    }
}
