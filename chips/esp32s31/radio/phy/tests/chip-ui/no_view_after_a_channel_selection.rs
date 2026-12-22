#![no_std]
use oer_chips_esp32s31_hal::peripherals::temperature_sensor::PoweredTemperature;
use oer_chips_esp32s31_hal::radio::ieee80211::client::WifiClocked;
use oer_chips_esp32s31_radio_phy::{
    NoopPhyObserver, RfOpen, wait::WaitTally,
};

/// A channel selection takes the view: its success gives the next, its
/// failure leaves RF out; the view it took is not used after it.
pub fn after_selection<T>(
    open: RfOpen<'_, '_, T>,
    sensor: &PoweredTemperature<'_>,
    clocked: &mut WifiClocked,
) where
    T: oer_portable_clock::Timer
        + oer_portable_settle::SettleCounter
        + oer_portable_clock::Clock
        + WaitTally,
{
    let channel = open.channel();
    let _selected =
        open.select_channel(clocked, sensor, &mut (), channel, &mut NoopPhyObserver);
    #[cfg(ui_reject)]
    let _ = open.state(); // ui-error: E0382
}
