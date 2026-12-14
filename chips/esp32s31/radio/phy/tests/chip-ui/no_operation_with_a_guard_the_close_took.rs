#![no_std]
use oer_chips_esp32s31_hal::peripherals::temperature_sensor::PoweredTemperature;
use oer_chips_esp32s31_radio_phy::{
    NoopPhyTargetObserver, PhyPlace, RomShortDelay, executor::wait::WaitTally,
};

pub async fn after_close<'a, T>(place: &mut PhyPlace<'a, T, RomShortDelay>, sensor: &PoweredTemperature<'_>)
where
    T: oer_portable_clock::Timer
        + oer_portable_settle::SettleCounter
        + oer_portable_clock::Clock
        + WaitTally,
{
    let mut platform = ();
    let Ok(registered) =
        oer_chips_esp32s31_radio_phy::register(&mut *place, sensor, NoopPhyTargetObserver).await
    else {
        return;
    };
    let open = registered.open;
    let Ok(_closed) =
        oer_chips_esp32s31_radio_phy::close::<_, RomShortDelay, _>(open, sensor, &mut platform).await
    else {
        return;
    };
    #[cfg(ui_reject)]
    let _ = open.state(); // ui-error: E0382
}
