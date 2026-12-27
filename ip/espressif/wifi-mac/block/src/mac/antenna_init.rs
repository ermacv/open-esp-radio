//! The complete cold MAC antenna transaction.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::{Index, bits::U32};

use super::Mac;

impl<P: Placement> Mac<P> {
    /// Apply all 34 fresh-read RMW edges of `hal_attenna_init`.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac_tx.o]`
    /// `hal_attenna_init`, size `0x5e`. The vendor symbol's original spelling
    /// is intentional. Both array traversals run over the eight queues' `LENGTH_CONTROL` words,
    /// from `0x20105510` down to `0x201051ac` with a `0x7c` stride.
    pub(crate) fn init_antenna(&mut self) {
        let vectors = &mut self.tx_queue_vector;
        // First complete reverse traversal: one fresh-read edge per word.
        for bank in Index::every().rev() {
            vectors.modify_length_control(bank, |w| {
                w.clear_txrx_queue_antenna_last()
                    .clear_txrx_queue_antenna_value()
                    .clear_txrx_queue_antenna_enable();
            });
        }

        // Second complete reverse traversal: the blob deliberately samples
        // each word again before every one of these three updates.
        for bank in Index::every().rev() {
            vectors.modify_length_control(bank, |w| {
                w.clear_tx_queue_antenna_last();
            });
            vectors.modify_length_control(bank, |w| {
                w.set_tx_queue_antenna_enable();
            });
            vectors.modify_length_control(bank, |w| {
                w.clear_tx_queue_antenna_value();
            });
        }

        let init = &mut self.antenna_init;
        init.modify_common_control(|w| {
            w.set_bits_0_1_opaque(U32::constant::<0>())
                .clear_bit_2_opaque();
        });
        init.modify_common_control(|w| {
            w.set_bit_5_opaque();
        });
    }
}

#[cfg(test)]
mod tests;
