#![no_std]
use oer_protocols_ieee80211_core_roles_sta::ftm::{FtmRequester, FtmTransmission};
use oer_protocols_ieee80211_core_upper_mac::rate_control::MpduOutcome;
use oer_portable_time_values::Instant;

pub fn complete<'r, const N: usize>(
    owner: &mut FtmRequester<'r, N>,
    sent: FtmTransmission<'r>,
    now: Instant,
) {
    let _ = owner.complete(sent, MpduOutcome::Acknowledged, now);
    #[cfg(ui_reject)]
    let _ = owner.complete(sent, MpduOutcome::Acknowledged, now); // ui-error: E0382
}
