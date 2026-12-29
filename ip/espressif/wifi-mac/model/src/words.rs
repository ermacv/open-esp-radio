//! The words of the MAC's block that a comparison names, each by its byte offset in the block: what a
//! test or a tool outside the unit writes an expectation with.

use oer_ip_espressif_wifi_mac_block::registers as wifi_mac;
use oer_portable_machine_model::offset;
use oer_portable_values_address_space::Offset;

/// The bank's enable word.
pub const INTERRUPT_ENABLE: Offset = offset!(wifi_mac::enable::OFFSET);
/// The bank's status word.
pub const INTERRUPT_STATUS: Offset = offset!(wifi_mac::status::OFFSET);
/// The bank's raw word.
pub const INTERRUPT_RAW: Offset = offset!(wifi_mac::raw::OFFSET);
/// The second bank's enable word.
pub const SECOND_INTERRUPT_ENABLE: Offset = offset!(wifi_mac::interrupt_1_enable::OFFSET);
/// The second bank's clear word.
pub const SECOND_INTERRUPT_CLEAR: Offset = offset!(wifi_mac::interrupt_1_clear::OFFSET);
/// The bank's clear word.
pub const INTERRUPT_CLEAR: Offset = offset!(wifi_mac::clear::OFFSET);
/// The two priorities of reception.
pub const RECEIVE_PRIORITIES: Offset = offset!(wifi_mac::rx_pti::OFFSET);
/// The default priority and its enable.
pub const DEFAULT_PRIORITY: Offset = offset!(wifi_mac::default_control::OFFSET);
/// The word whose bit 0 clears the statistics.
pub const STATISTICS_CLEAR: Offset = offset!(wifi_mac::aux_enable::OFFSET);
/// What rose on the transmit queues but a completion.
pub const TX_QUEUE_STATE: Offset = offset!(wifi_mac::queue_state::OFFSET);
/// The clear word of [`TX_QUEUE_STATE`].
pub const TX_QUEUE_STATE_CLEAR: Offset = offset!(wifi_mac::queue_state_clear::OFFSET);
/// The receive walker's control word, its enable among it.
pub const RX_CONTROL: Offset = offset!(wifi_mac::rx_control::OFFSET);
/// The walker's BASE.
pub const RX_BASE: Offset = offset!(wifi_mac::rx_descriptor_base::OFFSET);
/// The cold handshake's request and answer.
pub const COLD_HANDSHAKE: Offset = offset!(wifi_mac::cold_handshake_control::OFFSET);
/// The station's interface word of the crypto block: its cipher.
pub const STATION_CIPHER: Offset = offset!(wifi_mac::interface_control::OFFSET);
/// The key table's first word; its entries lie one after another.
pub const KEY_TABLE: Offset = offset!(wifi_mac::entry_peer_low::OFFSET);
/// The key table's words.
pub const KEY_TABLE_WORDS: usize =
    wifi_mac::entry_peer_low::COUNT * wifi_mac::entry_peer_low::STRIDE / 4;
/// The word that a tuning writes: the primary channel's place and the smallest powers.
pub const CHANNEL: Offset = offset!(wifi_mac::channel_tx_offset_control::OFFSET);
/// The primary 20 MHz channel's place in [`CHANNEL`].
pub const PRIMARY_PLACE: u32 = wifi_mac::channel_tx_offset_control::PRIMARY_20_CHANNEL_OFFSET_MASK;
