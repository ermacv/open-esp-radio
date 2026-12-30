//! The table's words and the three edges behind it.

use oer_portable_values_bounded::{Index, bits::U32};

use super::{LastBufferRule, LastBufferRules};
use crate::mac::tests::same;
use crate::registers::last_rx_rule_place::Origin;

/// The rules of the vendor, by their octets.
const VENDORS: LastBufferRules = LastBufferRules::new(&[
    LastBufferRule::in_body::<0x06, 2>([0x08, 0x06]),
    LastBufferRule::in_body::<0x06, 2>([0x08, 0x08]),
    LastBufferRule::in_body::<0x06, 2>([0x88, 0x8e]),
    LastBufferRule::in_body::<0x1c, 4>([0, 67, 0, 68]),
    LastBufferRule::in_body::<0x1c, 4>([0, 68, 0, 67]),
    LastBufferRule::in_body::<0x11, 1>([1]),
]);

/// What he stores for them: an offset, a pattern and a mask.
///
/// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac.o]::mac_last_rxbuf_init`.
const STORED: [(u8, u32, u32); 6] = [
    (0x06, 0x0000_0608, 0x0000_ffff),
    (0x06, 0x0000_0808, 0x0000_ffff),
    (0x06, 0x0000_8e88, 0x0000_ffff),
    (0x1c, 0x4400_4300, 0xffff_ffff),
    (0x1c, 0x4300_4400, 0xffff_ffff),
    (0x11, 0x0000_0001, 0x0000_00ff),
];

/// `table` makes the rules of `stored`, in their order, and turns `on` on.
fn publishes(table: LastBufferRules, stored: &[(u8, u32, u32)], on: U32<7>) {
    same(
        |mac| mac.init_last_rx_buffer(table),
        |mac| {
            for (index, (offset, pattern, mask)) in Index::<7>::every().zip(stored) {
                mac.words.write_last_rx_rule_place(index, |w| {
                    w.set_offset(*offset)
                        .set_interfaces(U32::constant::<3>())
                        .set_origin(Origin::Body);
                });
                mac.words.write_last_rx_rule_pattern(index, |w| {
                    w.set_value(*pattern);
                });
                mac.words.write_last_rx_rule_mask(index, |w| {
                    w.set_value(*mask);
                });
            }
            mac.words.modify_last_rx_buffer_control(|w| {
                w.set_rules_on_high(on);
            });
            mac.words.modify_last_rx_buffer_control(|w| {
                w.set_rules_on_low(on);
            });
            mac.words.modify_rx_csi_control(|w| {
                w.set_last_rx_buffer_rules();
            });
        },
    );
}

#[test]
fn the_vendors_octets_make_his_words() {
    publishes(VENDORS, &STORED, U32::constant::<0b111_1110>());
}

/// The first rule is on by the highest bit, and the places behind the last rule stay as they are, off.
#[test]
fn a_shorter_table_leaves_the_rest_off() {
    const TWO: LastBufferRules = LastBufferRules::new(&[
        LastBufferRule::in_body::<0x06, 2>([0x88, 0x8e]),
        LastBufferRule::in_body::<0x11, 3>([1, 2, 3]),
    ]);
    publishes(
        TWO,
        &[
            (0x06, 0x0000_8e88, 0x0000_ffff),
            (0x11, 0x0003_0201, 0x00ff_ffff),
        ],
        U32::constant::<0b110_0000>(),
    );
}
