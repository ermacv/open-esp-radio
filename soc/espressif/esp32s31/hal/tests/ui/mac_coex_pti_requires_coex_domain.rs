#![no_std]
use oer_soc_espressif_esp32s31_hal::{radio::coex::CoexPti, radio::ieee80211::init::MacCoexPti};

pub fn project(pti: CoexPti) {
    let _ = MacCoexPti::from(pti);
    #[cfg(ui_reject)]
    let _ = MacCoexPti::from(16_u8); // ui-error: E0277
    #[cfg(ui_reject)]
    let _ = CoexPti(16); // ui-error: E0423
}
