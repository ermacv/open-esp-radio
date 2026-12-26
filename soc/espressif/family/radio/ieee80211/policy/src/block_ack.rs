//! The Espressif station's Block Ack policy: the TX agreements it
//! negotiates once connected, its Dialog Token sequence and how long a
//! receive reorder window waits for a missing MPDU.

use oer_portable_time_values::Duration;
use oer_protocols_ieee80211_core_upper_mac::block_ack::DialogTokenSequence;
use oer_protocols_ieee80211_wire::{management::DialogToken, qos::WmmUserPriority};

/// TX Block Ack TIDs the vendor station negotiates when its connection
/// completes, in order.
///
/// SOURCE(esp32s31): complete `libnet80211[wl_cnx.o]::cnx_auth_done`
/// invokes `ieee80211_ampdu_request` for TIDs 0, 7 and 5 in this order.
pub const STA_TX_BLOCK_ACK_TIDS: [WmmUserPriority; 3] = [
    WmmUserPriority::UP0,
    WmmUserPriority::UP7,
    WmmUserPriority::UP5,
];

/// The vendor's Dialog Tokens: one archive-static token shared by every
/// agreement, from 1 on, modulo 63.
///
/// SOURCE(esp32s31): complete `libnet80211[ieee80211_ht.o]::ieee80211_ampdu_request`
/// increments one archive-static token modulo 63.
pub const DIALOG_TOKENS: DialogTokenSequence = DialogTokenSequence {
    first: DialogToken::new(1),
    lowest: DialogToken::ZERO,
    highest: DialogToken::new(62),
};

/// How long a receive reorder window holds a buffered run behind a missing
/// MPDU before it releases the run past the gap, from the first MPDU it
/// retains.
///
/// SOURCE(esp32s31): complete `libnet80211[ieee80211_ht.o]::ieee80211_ampdu_reorder`
/// starts its reorder age timer with 0x493e0 exactly when the first frame is
/// retained; the timer is armed through the microsecond OSI timer-arm slot,
/// a 300,000 us edge.
pub const RX_REORDER_GAP_TIMEOUT: Duration = Duration::from_micros(300_000);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dialog_token_wraps_modulo_sixty_three() {
        let next = |token| DIALOG_TOKENS.next(DialogToken::new(token)).value();
        assert_eq!(DIALOG_TOKENS.next(DIALOG_TOKENS.first).value(), 2);
        assert_eq!(next(61), 62);
        assert_eq!(next(62), 0);
        assert_eq!(next(0), 1);
    }
}
