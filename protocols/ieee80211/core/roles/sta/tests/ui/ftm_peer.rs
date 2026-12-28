#![no_std]
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_core_roles_sta::ftm::FtmIdle;
use oer_portable_time_values::Instant;

pub fn start<const N: usize>(idle: FtmIdle<'_, N>, peer: IndividualAddress, now: Instant) {
    #[cfg(ui_reject)]
    idle.start(peer.get(), now); // ui-error: E0308
    #[cfg(not(ui_reject))]
    idle.start(peer, now);
}
