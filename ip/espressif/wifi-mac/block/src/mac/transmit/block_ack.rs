//! The BlockAck a transmit queue captured.

use oer_portable_machine_mmio::Placement;

use super::MacTxBlockAck;
use crate::mac::{Mac, values::MacTxQueueIndex};

/// The three words copied by `hal_mac_tx_get_blockack` for queues zero to
/// three, and those of queue four at its bank: the starting sequence and the bitmap's two halves.
macro_rules! tx_block_ack_words {
    ($block:expr, $control:ident, $bitmap_low:ident, $bitmap_high:ident) => {{
        let control = $block.$control();
        (
            control.starting_sequence(),
            $block.$bitmap_low().bitmap(),
            $block.$bitmap_high().bitmap(),
        )
    }};
}

impl<P: Placement> Mac<P> {
    /// The BlockAck the queue captured, if one came. Its three words are not
    /// cleared at a completion: what they hold without the fourth word's bit is
    /// an earlier one's.
    ///
    /// SOURCE(esp32s31): complete `libpp[hal_mac_tx.o]::hal_mac_tx_get_blockack`, its three words. The
    /// bit is `BA` in the text of `libpp[hal_debug.o]::dbg_dump_txq_txinfo`; the
    /// vendor prints it and decides nothing by it, so that it is asked is ours.
    #[optimize(speed)] pub(super) fn captured_block_ack(&self, queue: MacTxQueueIndex) -> Option<MacTxBlockAck> {
        let words = &self.words;
        let (starting_sequence, bitmap_low, bitmap_high) = match queue {
            MacTxQueueIndex::Zero => tx_block_ack_words!(
                words,
                read_tx_block_ack_control_sequence_q0,
                read_tx_block_ack_bitmap_low_q0,
                read_tx_block_ack_bitmap_high_q0
            ),
            MacTxQueueIndex::One => tx_block_ack_words!(
                words,
                read_tx_block_ack_control_sequence_q1,
                read_tx_block_ack_bitmap_low_q1,
                read_tx_block_ack_bitmap_high_q1
            ),
            MacTxQueueIndex::Two => tx_block_ack_words!(
                words,
                read_tx_block_ack_control_sequence_q2,
                read_tx_block_ack_bitmap_low_q2,
                read_tx_block_ack_bitmap_high_q2
            ),
            MacTxQueueIndex::Three => tx_block_ack_words!(
                words,
                read_tx_block_ack_control_sequence_q3,
                read_tx_block_ack_bitmap_low_q3,
                read_tx_block_ack_bitmap_high_q3
            ),
            MacTxQueueIndex::Four => tx_block_ack_words!(
                words,
                read_tx_block_ack_control_sequence_q4,
                read_tx_block_ack_bitmap_low_q4,
                read_tx_block_ack_bitmap_high_q4
            ),
        };
        let came = match queue {
            MacTxQueueIndex::Zero => words
                .read_tx_block_ack_transmitter_address_high_q0()
                .block_ack_received(),
            MacTxQueueIndex::One => words
                .read_tx_block_ack_transmitter_address_high_q1()
                .block_ack_received(),
            MacTxQueueIndex::Two => words
                .read_tx_block_ack_transmitter_address_high_q2()
                .block_ack_received(),
            MacTxQueueIndex::Three => words
                .read_tx_block_ack_transmitter_address_high_q3()
                .block_ack_received(),
            MacTxQueueIndex::Four => words
                .read_tx_block_ack_transmitter_address_high_q4()
                .block_ack_received(),
        };
        came.then(|| MacTxBlockAck {
            starting_sequence,
            bitmap: u64::from(bitmap_high) << 32 | u64::from(bitmap_low),
        })
    }
}
