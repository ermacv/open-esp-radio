#![no_std]
use oer_chips_esp32s31_radio_phy::owner::{Parts, RfOpen};

pub fn forge<S: Parts>(parts: &mut S) {
    #[cfg(ui_reject)]
    let _forged = RfOpen(parts); // ui-error: E0423
    let _ = parts;
}
