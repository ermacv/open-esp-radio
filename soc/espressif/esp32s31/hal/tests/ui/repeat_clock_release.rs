#![no_std]
use oer_soc_espressif_esp32s31_hal::{radio::domain::RadioDomain, radio::ieee80211::client::WifiClocked};
pub fn release(
    clocked: WifiClocked,
    radio: &mut RadioDomain,
) {
    let first = clocked.release_clocks(radio);
    #[cfg(ui_reject)]
    let _second = clocked.release_clocks(radio); // ui-error: E0382
    drop(first);
}
