//! A start's backoff as the number that the MAC counts.
//!
//! The MAC counts it from when the medium fell idle, AIFS first, and not from the start.
//! SOURCE(esp32s31): HW_WIFIMAC_BACKOFF_FROM_IDLE_20261229. A draw that is to count from its start is
//! written with the slots that have passed until then ([`CountsFrom::Start`]), and alone where another sent meanwhile:
//! the MAC counts it anew behind that.

use core::num::NonZeroU64;

use oer_ip_espressif_wifi_mac_block::MacBackoff;
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U16;
use oer_protocols_ieee80211_contracts_lower_mac::{Contention, CountsFrom, Ieee80211Capabilities};

/// aSIFSTime at 2.4 GHz.
///
/// SOURCE: IEEE Std 802.11-2024, Table 19-25.
const SIFS: Duration = Duration::from_micros(10);
/// The slot that the MAC counts by: aSlotTime, the short one.
///
/// SOURCE: IEEE Std 802.11-2024, Table 19-25; HW_WIFIMAC_BACKOFF_FROM_IDLE_20261229.
const SLOT_MICROS: NonZeroU64 = match NonZeroU64::new(9) {
    Some(micros) => micros,
    None => panic!("a slot is no nought"),
};
/// From the end of the MAC's wait for an answer that did not come to the port's read of that end: the handler and the
/// wake. The slots begin behind that wait (IEEE Std 802.11-2024, 10.23.2.4, c)), which is 39 us at the least
/// (10.23.2.2: SIFS, a slot and aRxPHYStartDelay). From the frame's end to the read 98 to 103 us were seen, so this is
/// their difference at its upper side: more costs the repeat time, and less lets the smallest draws run out
/// before the start.
///
/// SOURCE(esp32s31): HW_WIFIMAC_TX_END_READ_20261229.
const UNSEEN: Duration = Duration::from_micros(64);

/// The number of `contention` for a start before which the medium has been `idle` for so long, since the last end was
/// read; none where somebody sent since that end, or there was none.
///
/// Behind another's frame the MAC counts anew, so the draw is written alone: what passed before that frame would be
/// waited for a second time. A number past the field is the draw alone too: such a start goes in step with nobody.
#[optimize(speed)] pub(super) fn number<K: Ieee80211Capabilities>(
    contention: Contention<K>,
    idle: Option<Duration>,
) -> MacBackoff {
    let draw = contention.backoff.field::<{ MacBackoff::WIDTH }>();
    let passed = match (contention.counts, idle) {
        (CountsFrom::Start, Some(idle)) => slots(idle, contention.aifsn.get()),
        (CountsFrom::Idle, _) | (CountsFrom::Start, None) => 0,
    };
    let sum = u16::try_from(passed)
        .ok()
        .and_then(|passed| passed.checked_add(draw.get()))
        .and_then(|sum| U16::new(sum).ok());
    MacBackoff::slots(sum.unwrap_or(draw))
}

/// The slots of an idle medium that the MAC counted from a frame's unanswered end to a start `behind` whose read, an AIFS
/// of `aifsn` slots before them.
fn slots(behind: Duration, aifsn: u8) -> u64 {
    let aifs = u64::from(aifsn).saturating_mul(SLOT_MICROS.get());
    let idle = behind.saturating_add(UNSEEN).saturating_sub(SIFS);
    let counted = idle.as_micros().saturating_sub(aifs);
    // The next whole slot.
    counted.saturating_add(SLOT_MICROS.get().wrapping_sub(1)) / SLOT_MICROS
}

#[cfg(test)]
mod tests;
