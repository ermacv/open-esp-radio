#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::{
    InterfaceLayout, PortPools, RadioLayout, RadioPort, Released, RoomsHome, Station, StopRight,
};
use oer_protocols_radio_contracts_installation::branded;
// An installation that returns was released.
type Layout = RadioLayout<(InterfaceLayout<Station, 1, 1, 1>,)>;

pub async fn installed() {
    branded::<PortPools<Layout>, _>(async |mint, _grant| { // ui-error: E0308
        let install = mint.into_pools();
        #[cfg(ui_reject)]
        return (install.stopped, ());
        #[cfg(not(ui_reject))]
        {
            drop(install);
            core::future::pending().await
        }
    })
    .await
}

pub fn released<'id, P: RadioPort<'id>>(
    port: &mut P,
    rooms: RoomsHome<'id>,
    right: StopRight<'id>,
) -> Released<'id> {
    port.release(rooms, right)
}
