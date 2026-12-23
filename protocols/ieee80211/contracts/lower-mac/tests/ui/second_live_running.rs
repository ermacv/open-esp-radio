#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::{LiveRunning, PortKey, Running, Starting};
// One run has one controller's half: the port's key makes it with the
// machine's, and nothing makes a second.
pub fn halves<'id>(
    key: &PortKey<'id>,
    starting: Starting<'id>,
) -> (Running<'id>, LiveRunning<'id>) {
    let (running, live) = key.started(starting);
    #[cfg(ui_reject)]
    let _made = LiveRunning { brand: core::marker::PhantomData }; // ui-error: E0451
    (running, live)
}
