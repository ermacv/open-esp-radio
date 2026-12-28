#![no_std]
use oer_protocols_ieee80211_core_roles_sta::twt::{
    IndividualTwtPolicy, IndividualTwtRequester, IndividualTwtRoom,
};
use oer_portable_time_values::Instant;

pub fn anew(room: &mut IndividualTwtRoom, policy: IndividualTwtPolicy, now: Instant) {
    let owed = IndividualTwtRequester::new(room, policy).service(now);
    #[cfg(ui_reject)]
    let _ = IndividualTwtRequester::new(room, policy); // ui-error: E0499
    drop(owed);
    let _ = IndividualTwtRequester::new(room, policy);
}
