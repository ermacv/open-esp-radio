#![no_std]
use oer_protocols_ieee80211_core_security_rsn::sae::SaeKeys;
pub fn borrow<E: oer_portable_crypto_contracts_engine::engines::Engines>(
    keys: &SaeKeys,
    engines: &mut E,
) -> Result<[u8; 34], E::Stop> {
    #[cfg(ui_reject)]
    let _ = &keys.kck; // ui-error: E0616
    // The KCK has no reader: it keys the Confirm alone.
    keys.own_confirm(1, engines)
}
