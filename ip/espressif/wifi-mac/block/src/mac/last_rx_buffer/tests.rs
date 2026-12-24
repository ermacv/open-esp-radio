//! The last-RX-buffer table and its enable edges.

use oer_portable_values_bounded::{Index, bits::U32};

use crate::mac::tests::{same, stored};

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

/// The whole-word stores land whole, the bits no field names among them.
#[test]
fn the_table_takes_every_word_of_the_vendor_s_whole() {
    for fill in [0, u32::MAX] {
        let stored = stored(fill, |mac| mac.init_last_rx_buffer());
        assert_eq!(stored.get(..18), Some(TABLE.concat().as_slice()));
        assert_eq!(stored.len(), 21, "the table and its three edges");
    }
}

#[test]
fn each_entry_is_stored_in_its_place_and_the_three_edges_follow() {
    same(
        |mac| mac.init_last_rx_buffer(),
        |mac| {
            let table = &mut mac.last_rx_buffer;
            for (index, [control, parameter_a, _]) in Index::<6>::every().into_iter().zip(TABLE) {
                table.write_entry_control(index, |w| {
                    w.set_bits_0_31_opaque(control);
                });
                table.write_entry_parameter_a(index, |w| {
                    w.set_bits_0_31_opaque(parameter_a);
                });
                match index.get() {
                    0 => table.initialize_mac_last_rx_buffer_entries_entry_parameter_b0(),
                    1 => table.initialize_mac_last_rx_buffer_entries_entry_parameter_b1(),
                    2 => table.initialize_mac_last_rx_buffer_entries_entry_parameter_b2(),
                    3 => table.initialize_mac_last_rx_buffer_entries_entry_parameter_b3(),
                    4 => table.initialize_mac_last_rx_buffer_entries_entry_parameter_b4(),
                    _ => table.write_entry_parameter_b(index, |w| {
                        w.set_bits_0_11_opaque(U32::constant::<0xff>());
                    }),
                }
            }
            table.modify_last_rx_buffer_control(|w| {
                w.set_bits_8_13_opaque(U32::constant::<0x3f>());
            });
            table.modify_last_rx_buffer_control(|w| {
                w.set_bits_1_6_opaque(U32::constant::<0x3f>());
            });
            mac.rx_csi_control.modify_rx_csi_control(|w| {
                w.set_bit_27_opaque();
            });
        },
    );
}
