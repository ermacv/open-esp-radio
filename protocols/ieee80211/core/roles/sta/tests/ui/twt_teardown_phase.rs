#![no_std]
use oer_protocols_ieee80211_core_roles_sta::twt::{IndividualTwtHeldFlow, IndividualTwtIdleFlow};
use oer_portable_time_values::Instant;

pub fn teardown(held: IndividualTwtHeldFlow<'_>, now: Instant) {
    held.queue_teardown(now);
}

pub fn idle(_flow: IndividualTwtIdleFlow<'_>, _now: Instant) {
    #[cfg(ui_reject)]
    _flow.queue_teardown(_now); // ui-error: E0599
}
