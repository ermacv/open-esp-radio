//! The path of the low rates.

use oer_ip_espressif_wifi_bb_block::registers::dictionaries::LowRate;

use super::on_journal::{Clock, same};

/// SOURCE(esp32s31): complete rev0 ROM `phy_enable_low_rate` and `phy_disable_low_rate`.
#[test]
fn the_path_switches_all_three_edges() {
    for state in [LowRate::Enabled, LowRate::Disabled] {
        same(
            |bb| bb.low_rate.clocked(&Clock).set_low_rate(state),
            |bb| {
                bb.low_rate.modify_low_rate_primary_control(|w| {
                    w.set_low_rate_enable_first(state);
                });
                bb.low_rate.modify_low_rate_primary_control(|w| {
                    w.set_low_rate_enable_second(state);
                });
                bb.low_rate.modify_low_rate_secondary_control(|w| {
                    w.set_low_rate_enable(state);
                });
            },
        );
    }
}
