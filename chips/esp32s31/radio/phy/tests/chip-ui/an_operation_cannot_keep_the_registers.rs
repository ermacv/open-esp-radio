#![no_std]
use oer_chips_esp32s31_hal::peripherals::temperature_sensor::PoweredTemperature;
use oer_chips_esp32s31_radio_phy::{NoopPhyTargetObserver, RfOpen, RomShortDelay, executor::wait::WaitTally, tracking::Decided};

pub fn hold<T>(mut open: RfOpen<'_, T, RomShortDelay>, sensor: &PoweredTemperature<'_>, decided: Decided)
where
    T: oer_portable_clock::Timer
        + oer_portable_settle::SettleCounter
        + oer_portable_clock::Clock
        + WaitTally,
{
    let _ = open.radio();
    let pass = oer_chips_esp32s31_radio_phy::track(open, sensor, NoopPhyTargetObserver, decided);
    #[cfg(ui_reject)]
    open.radio().enable_wifi_rx(); // ui-error: E0382
    drop(pass);
}
