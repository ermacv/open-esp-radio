#![no_std]
use oer_chips_esp32s31_hal::peripherals::temperature_sensor::PoweredTemperature;
use oer_chips_esp32s31_hal::radio::ieee80211::client::WifiClocked;
use oer_chips_esp32s31_radio_phy::{
    NoopPhyObserver, PhyPlace, wait::WaitTally,
};

pub async fn beside<'a, T>(
    place: &mut PhyPlace<'a, T>,
    sensor: &PoweredTemperature<'_>,
    clocked: &mut WifiClocked,
) where
    T: oer_portable_clock::Timer
        + oer_portable_settle::SettleCounter
        + oer_portable_clock::Clock
        + WaitTally,
{
    let Ok(mut phy) =
        oer_chips_esp32s31_radio_phy::register(&mut *place, sensor, NoopPhyObserver).await
    else {
        return;
    };
    let mut other = ();
    #[cfg(ui_reject)]
    let _channel = clocked.channel_hal(&mut other, phy.radio(), sensor); // ui-error: E0308
    let _ = (&mut other, &mut *clocked, phy.radio());
}
