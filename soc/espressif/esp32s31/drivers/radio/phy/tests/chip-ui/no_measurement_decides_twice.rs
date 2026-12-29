#![no_std]
use oer_soc_espressif_esp32s31_drivers_radio_phy::tracking::{
    Branch, Busy, Common, Measured, TrackingDecision,
};

const ALL: TrackingDecision = TrackingDecision {
    rfpll: Branch::Run,
    tx_power: Branch::Run,
    common: Common::Run(Busy::GoOn),
    transmit: Branch::Run,
};

/// A measurement is used once: the decision takes it.
pub fn twice(measured: Measured) {
    let _first = measured.decide(ALL);
    #[cfg(ui_reject)]
    let _second = measured.decide(ALL); // ui-error: E0382
}
