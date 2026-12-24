#![no_std]
use oer_protocols_ieee80211_core_roles_sta::join::association::StaAssociationRuntime;
use oer_portable_time_values::Instant;

pub fn poll(runtime: StaAssociationRuntime, now: Instant) {
    let _outcome = runtime.poll(now);
    #[cfg(ui_reject)]
    let _again = runtime.poll(now); // ui-error: E0382
}
