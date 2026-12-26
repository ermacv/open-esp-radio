//! How long the Espressif stack's receive reorder window waits for a missing MPDU.

use oer_portable_time_values::Duration;

/// How long a receive reorder window holds a buffered run behind a missing
/// MPDU before it releases the run past the gap, from the first MPDU it
/// retains.
///
/// SOURCE(esp32s31): complete `libnet80211[ieee80211_ht.o]::ieee80211_ampdu_reorder`
/// starts its reorder age timer with 0x493e0 exactly when the first frame is
/// retained; the timer is armed through the microsecond OSI timer-arm slot,
/// a 300,000 us edge.
pub const RX_REORDER_GAP_TIMEOUT: Duration = Duration::from_micros(300_000);
