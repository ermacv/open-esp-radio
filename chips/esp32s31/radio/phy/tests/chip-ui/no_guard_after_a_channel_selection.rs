#![no_std]
use oer_chips_esp32s31_hal::peripherals::temperature_sensor::PoweredTemperature;
use oer_chips_esp32s31_hal::radio::ieee80211::client::WifiClocked;
use oer_chips_esp32s31_radio_phy::{
    NoopPhyTargetObserver, PhyPlace, RomShortDelay, executor::wait::WaitTally,
};

/// A channel selection takes the guard: its success gives it back, its
/// failure takes the PHY down; the guard it took is not used after it.
pub async fn after_selection<'a, T>(
    place: &mut PhyPlace<'a, T, RomShortDelay>,
    sensor: &PoweredTemperature<'_>,
    clocked: &mut WifiClocked,
) where
    T: oer_portable_clock::Timer
        + oer_portable_settle::SettleCounter
        + oer_portable_clock::Clock
        + WaitTally,
{
    let mut platform = ();
    let mut observer = NoopPhyTargetObserver;
    let Ok(registered) =
        oer_chips_esp32s31_radio_phy::register(&mut *place, sensor, NoopPhyTargetObserver).await
    else {
        return;
    };
    let open = registered.open;
    let channel = open.channel();
    let _selected = oer_chips_esp32s31_radio_phy::select_channel(
        open,
        clocked,
        sensor,
        &mut platform,
        channel,
        &mut observer,
    )
    .await;
    #[cfg(ui_reject)]
    let _ = open.state(); // ui-error: E0382
}
