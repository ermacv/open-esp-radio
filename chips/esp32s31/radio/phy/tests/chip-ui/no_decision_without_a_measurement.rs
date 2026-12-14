#![no_std]
use oer_chips_esp32s31_radio_phy::tracking::{Branch, TrackingDecision};

const ALL: TrackingDecision = TrackingDecision {
    rfpll: Branch::Run,
    tx_power: Branch::Run,
    common: Branch::Run,
    transmit: Branch::Run,
};

/// A pass's decision is made only on a measurement the PHY made: the
/// measurement has no public constructor.
pub fn forged() {
    let _ = ALL;
    #[cfg(ui_reject)]
    let _ = oer_chips_esp32s31_radio_phy::tracking::Measured::new(
        oer_chips_esp32s31_radio_phy::tracking::Temperature::from_sensor_units(0),
    ); // ui-error: E0624
}
