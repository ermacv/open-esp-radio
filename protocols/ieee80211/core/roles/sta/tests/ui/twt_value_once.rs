#![no_std]
use oer_protocols_ieee80211_core_roles_sta::twt::{IndividualTwtInstall, IndividualTwtRequester};
use oer_portable_time_values::Instant;

pub fn twice<'r>(
    owner: &mut IndividualTwtRequester<'r>,
    install: IndividualTwtInstall<'r>,
    _now: Instant,
) {
    owner.installed(install);
    #[cfg(ui_reject)]
    owner.not_installed(install, _now); // ui-error: E0382
}
