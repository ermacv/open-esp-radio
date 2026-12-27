//! The complete last-RX-buffer table initialization.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::{Index, bits::U32};

use super::Mac;
use crate::registers::LastRxBuffer;

/// One entry's first two words, in the vendor's store order.
fn entry<P: Placement>(
    table: &mut LastRxBuffer<P>,
    index: Index<6>,
    control: u32,
    parameter_a: u32,
) {
    table.write_entry_control(index, |w| {
        w.set_bits_0_31_opaque(control);
    });
    table.write_entry_parameter_a(index, |w| {
        w.set_bits_0_31_opaque(parameter_a);
    });
}

impl<P: Placement> Mac<P> {
    /// Publish all six table entries, then their three enable edges.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac.o]::mac_last_rxbuf_init`, size
    /// `0xd2` (BLOB_LIBPP_MAC_LAST_RXBUF_INIT). The third word of entries zero
    /// to four is a whole one (`0x0000ffff` three times, then `0xffffffff`
    /// twice), the model's step of that entry; entry five's is the described
    /// field of twelve bits, stored from zero.
    pub(crate) fn init_last_rx_buffer(&mut self) {
        let table = &mut self.last_rx_buffer;
        entry(table, Index::constant::<0>(), 0x0002_3006, 0x0000_0608);
        table.initialize_mac_last_rx_buffer_entries_entry_parameter_b0();
        entry(table, Index::constant::<1>(), 0x0002_3006, 0x0000_0808);
        table.initialize_mac_last_rx_buffer_entries_entry_parameter_b1();
        entry(table, Index::constant::<2>(), 0x0002_3006, 0x0000_8e88);
        table.initialize_mac_last_rx_buffer_entries_entry_parameter_b2();
        entry(table, Index::constant::<3>(), 0x0002_301c, 0x4400_4300);
        table.initialize_mac_last_rx_buffer_entries_entry_parameter_b3();
        entry(table, Index::constant::<4>(), 0x0002_301c, 0x4300_4400);
        table.initialize_mac_last_rx_buffer_entries_entry_parameter_b4();
        entry(table, Index::constant::<5>(), 0x0002_3011, 0x0000_0001);
        table.write_entry_parameter_b(Index::constant::<5>(), |w| {
            w.set_bits_0_11_opaque(U32::constant::<0xff>());
        });

        // Preserve the two distinct fresh-read edges from the complete leaf.
        table.modify_last_rx_buffer_control(|w| {
            w.set_bits_8_13_opaque(U32::constant::<0x3f>());
        });
        table.modify_last_rx_buffer_control(|w| {
            w.set_bits_1_6_opaque(U32::constant::<0x3f>());
        });
        self.rx_csi_control.modify_rx_csi_control(|w| {
            w.set_bit_27_opaque();
        });
    }
}

#[cfg(test)]
mod tests;
