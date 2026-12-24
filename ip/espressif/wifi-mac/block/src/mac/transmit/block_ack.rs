//! The BlockAck a transmit queue captured.

use oer_portable_machine_mmio::Placement;

use crate::mac::{Mac, values::MacTxQueueIndex};

/// The BlockAck positions one TX queue's result bank captures: the
/// `BITMAP` fields of its low and its high word.
///
/// SOURCE(esp32s31): register model `TX_BLOCK_ACK_BITMAP_LOW_Qn` and
/// `TX_BLOCK_ACK_BITMAP_HIGH_Qn` (`BLOB_LIBPP_DBG_READ_RX_BA`), both read by
/// `libpp[hal_mac_tx.o]::hal_mac_tx_get_blockack`.
pub const TX_BLOCK_ACK_BITMAP_BITS: u32 = crate::registers::tx_block_ack_bitmap_low_q0::BITMAP_WIDTH
    + crate::registers::tx_block_ack_bitmap_high_q0::BITMAP_WIDTH;

/// Result sampled for one completed TX hardware queue.
///
/// SOURCE(esp32s31): complete `libpp[hal_debug.o]::dbg_read_rx_ba`.
/// The three words of the BlockAck, and the result's bit, which is another
/// word's: the three are not cleared at a completion.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct TxBlockAckObservation {
    pub(super) control: u8,
    pub(super) starting_sequence: u16,
    pub(super) bitmap: u64,
    pub(super) block_ack_received: bool,
}

/// The three words copied by `hal_mac_tx_get_blockack` for queues zero to
/// three: control, starting sequence and the bitmap's two halves.
macro_rules! tx_block_ack_words {
    ($block:expr, $control:ident, $bitmap_low:ident, $bitmap_high:ident) => {{
        let control = $block.$control();
        (
            control.tid_or_control().to_u8(),
            control.starting_sequence().to_u16(),
            $block.$bitmap_low().bitmap(),
            $block.$bitmap_high().bitmap(),
        )
    }};
}

impl<P: Placement> Mac<P> {
    /// The BlockAck the queue captured, and whether one came.
    ///
    /// SOURCE(esp32s31): complete `libpp[hal_mac_tx.o]::hal_mac_tx_get_blockack`, its three words; the
    /// result bit is `dbg_read_rx_ba`'s.
    pub(super) fn read_tx_block_ack_observation(
        &self,
        queue: MacTxQueueIndex,
    ) -> TxBlockAckObservation {
        let block = &self.block_ack;
        let (control, starting_sequence, bitmap_low, bitmap_high) = match queue {
            MacTxQueueIndex::Zero => tx_block_ack_words!(
                block,
                read_tx_block_ack_control_sequence_q0,
                read_tx_block_ack_bitmap_low_q0,
                read_tx_block_ack_bitmap_high_q0
            ),
            MacTxQueueIndex::One => tx_block_ack_words!(
                block,
                read_tx_block_ack_control_sequence_q1,
                read_tx_block_ack_bitmap_low_q1,
                read_tx_block_ack_bitmap_high_q1
            ),
            MacTxQueueIndex::Two => tx_block_ack_words!(
                block,
                read_tx_block_ack_control_sequence_q2,
                read_tx_block_ack_bitmap_low_q2,
                read_tx_block_ack_bitmap_high_q2
            ),
            MacTxQueueIndex::Three => tx_block_ack_words!(
                block,
                read_tx_block_ack_control_sequence_q3,
                read_tx_block_ack_bitmap_low_q3,
                read_tx_block_ack_bitmap_high_q3
            ),
        };
        let block_ack_received = match queue {
            MacTxQueueIndex::Zero => block
                .read_tx_block_ack_transmitter_address_high_q0()
                .block_ack_received(),
            MacTxQueueIndex::One => block
                .read_tx_block_ack_transmitter_address_high_q1()
                .block_ack_received(),
            MacTxQueueIndex::Two => block
                .read_tx_block_ack_transmitter_address_high_q2()
                .block_ack_received(),
            MacTxQueueIndex::Three => block
                .read_tx_block_ack_transmitter_address_high_q3()
                .block_ack_received(),
        };
        TxBlockAckObservation {
            control,
            starting_sequence,
            bitmap: u64::from(bitmap_high) << 32 | u64::from(bitmap_low),
            block_ack_received,
        }
    }
}
