//! Audited ESP32-S31 Wi-Fi MAC DMA ownership boundary.
//!
//! This module owns the chip descriptor geometry, finite RX walker operations,
//! live ring state and permanently located RX arena. Protocol decoding and
//! executor policy deliberately remain above this leaf.

pub mod descriptor;
#[cfg(test)]
mod descriptor_publish_tests;
pub mod receive;
pub mod transmit;

use oer_ip_espressif_wifi_mac_block::TX_TAIL_BYTES;

use crate::layouts::{WifiRxControlPrefix, WifiRxControlTail};

/// Where a frame begins in a buffer, received or to be sent: behind the receive header.
pub const FRAME_AT: usize = WifiRxControlPrefix::SIZE + WifiRxControlTail::SIZE;

/// The floor of the MAC's buffers: what lies below it the MAC may write after a buffer's release,
/// and no slice reaches it. The two words from here to the frame are the receive header's last, and
/// the transmit entry's place.
///
/// SOURCE(esp32s31): the late octets are 48 to 55 (`HW_RX_HEADER_LATE_WRITE_20261118`,
/// `HW_RX_JOINED_HEADER_WHOLE_20261224`), and no octet from here on was written after the release of
/// a unit, not of HT's and HE's aggregates either (`HW_RX_NOTHING_LATE_ABOVE_THE_FLOOR_20261225`).
pub const FLOOR: usize = WifiRxControlPrefix::SIZE;

/// The longest MPDU of a buffer of `size` octets, without its MIC and FCS, received or to be sent:
/// behind it lies their room. A buffer too short for any has none.
pub const fn longest_mpdu(size: usize) -> usize {
    size.saturating_sub(FRAME_AT).saturating_sub(TX_TAIL_BYTES)
}
