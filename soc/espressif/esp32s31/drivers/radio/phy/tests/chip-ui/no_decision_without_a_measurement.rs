#![no_std]
use oer_soc_espressif_esp32s31_drivers_radio_phy::tracking::{
    Branch, Busy, Common, TrackingDecision,
};

const ALL: TrackingDecision = TrackingDecision {
    rfpll: Branch::Run,
    tx_power: Branch::Run,
    common: Common::Run(Busy::GoOn),
    transmit: Branch::Run,
};

/// A pass's decision is made only on a measurement the PHY made: the
/// measurement has no public constructor.
pub fn forged() {
    let _ = ALL;
    #[cfg(ui_reject)]
    let _ = oer_soc_espressif_esp32s31_drivers_radio_phy::tracking::Measured::new( // ui-error: E0624
        oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Temperature::from_celsius(0),
    );
}
