#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::{PhyRate, PortRate, PortRates};
// A rate is of the call that minted it: the channel may be another after it. So nothing that
// waits keeps one.
pub struct Waits<'k, K> {
    pub rate: Option<PortRate<'k, K>>,
}
pub fn waits<'id, P: PortRates<'id>>(
    port: &mut P,
    waits: &mut Waits<'_, P::Caps>,
    rate: PhyRate,
) -> bool {
    let _ = &waits;
    port.on_channel(|_, on| {
        let minted = on.rate(rate); // ui-error: E0521
        let carried = minted.is_some();
        #[cfg(ui_reject)]
        {
            waits.rate = minted; // ui-error: E0521
        }
        carried
    })
}
