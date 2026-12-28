#![no_std]
use oer_protocols_ieee80211_core_roles_sta::twt::{IndividualTwtIdleFlow, IndividualTwtProposal};
use oer_portable_time_values::Instant;

pub fn setup(idle: IndividualTwtIdleFlow<'_>, proposal: IndividualTwtProposal, now: Instant) {
    idle.queue_setup(proposal, now);
    #[cfg(ui_reject)]
    idle.queue_setup(proposal, now); // ui-error: E0382
}
