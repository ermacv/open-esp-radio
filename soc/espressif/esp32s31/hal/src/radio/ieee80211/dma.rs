//! Audited ESP32-S31 Wi-Fi MAC DMA ownership boundary.
//!
//! This module owns the transmit half; the receive ring is the MAC's unit's
//! ([`receive`](oer_ip_espressif_wifi_mac_block::receive)). Protocol decoding and
//! executor policy deliberately remain above this leaf.

pub mod descriptor;
pub mod transmit;

use oer_ip_espressif_wifi_mac_block::{TX_TAIL_BYTES, receive::FRAME_AT};

/// The longest MPDU of a buffer of `size` octets, without its MIC and FCS, received or to be sent:
/// behind it lies their room. A buffer too short for any has none.
pub const fn longest_mpdu(size: usize) -> usize {
    size.saturating_sub(FRAME_AT).saturating_sub(TX_TAIL_BYTES)
}
