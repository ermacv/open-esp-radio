//! The operations of the baseband's block on a journal of its register accesses.

mod agc;
mod channel;
mod configuration;
mod low_rate;
mod noise_floor;
mod on_journal;

use oer_ip_espressif_wifi_bb_block::registers::word_0c80_opaque::State;

use on_journal::same;

#[test]
fn the_gate_opens_and_closes_with_a_whole_word() {
    // SOURCE(esp32s31): ROM_REV0_PHY_OPEN_FE_BB_CLK, BLOB_LIBPHY_PHY_CLOSE_FE_BB_CLK.
    same(
        |bb| {
            bb.clock.open();
            bb.clock.close();
        },
        |bb| {
            for state in [State::Open, State::Closed] {
                bb.clock.write_word_0c80_opaque(|w| {
                    w.set_state(state);
                });
            }
        },
    );
}
