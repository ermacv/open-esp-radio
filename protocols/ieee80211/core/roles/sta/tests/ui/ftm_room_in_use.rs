#![no_std]
use oer_protocols_ieee80211_core_roles_sta::ftm::{FtmPolicy, FtmRequester, FtmRoom};
use oer_portable_time_values::Instant;

pub fn anew<const N: usize>(room: &mut FtmRoom<N>, policy: FtmPolicy<N>, now: Instant) {
    let owed = FtmRequester::new(room, policy).service(now);
    #[cfg(ui_reject)]
    let _ = FtmRequester::new(room, policy); // ui-error: E0499
    drop(owed);
    let _ = FtmRequester::new(room, policy);
}
