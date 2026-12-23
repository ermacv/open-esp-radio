#![no_std]
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_core_roles_sta::ftm::FtmRequester;
use oer_portable_time_values::Instant;
pub fn start<const N: usize>(requester: FtmRequester<N>, peer: IndividualAddress, now: Instant) {
    let session = match requester.start(peer, now) { Ok(session) => session, Err(_) => return };
    #[cfg(ui_reject)]
    let _second = requester.start(peer, now); // ui-error: E0382
    #[cfg(not(ui_reject))]
    {
        let (requester, _outcome) = session.cancel().into_parts();
        let _second = requester.start(peer, now);
    }
}
