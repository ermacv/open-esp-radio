//! The last-RX-buffer table and its enable edges.

use oer_portable_values_bounded::{Index, bits::U32};

use crate::{mac::tests::same, registers::last_rx_rule_place::Origin};

/// Entry by entry, its three words in the vendor's order.
///
/// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac.o]::mac_last_rxbuf_init`.
const TABLE: [[u32; 3]; 6] = [
    [0x0002_3006, 0x0000_0608, 0x0000_ffff],
    [0x0002_3006, 0x0000_0808, 0x0000_ffff],
    [0x0002_3006, 0x0000_8e88, 0x0000_ffff],
    [0x0002_301c, 0x4400_4300, 0xffff_ffff],
    [0x0002_301c, 0x4300_4400, 0xffff_ffff],
    [0x0002_3011, 0x0000_0001, 0x0000_00ff],
];

#[test]
fn each_entry_is_stored_in_its_place_and_the_three_edges_follow() {
    same(
        |mac| mac.init_last_rx_buffer(),
        |mac| {
            for (index, [place, pattern, mask]) in Index::<7>::every().zip(TABLE) {
                mac.words.write_last_rx_rule_place(index, |w| {
                    w.set_offset(U32::<8>::field::<0>(place).to_u8())
                        .set_interfaces(U32::field::<12>(place))
                        .set_origin(Origin::Body);
                });
                mac.words.write_last_rx_rule_pattern(index, |w| {
                    w.set_value(pattern);
                });
                mac.words.write_last_rx_rule_mask(index, |w| {
                    w.set_value(mask);
                });
            }
            mac.words.modify_last_rx_buffer_control(|w| {
                w.set_rules_on_high(U32::field::<0>(w.rules_on_high().get() | 0b111_1110));
            });
            mac.words.modify_last_rx_buffer_control(|w| {
                w.set_rules_on_low(U32::field::<0>(w.rules_on_low().get() | 0b111_1110));
            });
            mac.words.modify_rx_csi_control(|w| {
                w.set_last_rx_buffer_rules();
            });
        },
    );
}
