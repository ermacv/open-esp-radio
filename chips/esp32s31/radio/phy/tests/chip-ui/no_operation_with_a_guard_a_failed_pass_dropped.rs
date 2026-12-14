#![no_std]
use oer_chips_esp32s31_hal::peripherals::temperature_sensor::PoweredTemperature;
use oer_chips_esp32s31_radio_phy::{NoopPhyTargetObserver, RfOpen, RomShortDelay, executor::wait::WaitTally, tracking::Decided};

pub fn after_failure<T>(open: RfOpen<'_, '_, T, RomShortDelay>, sensor: &PoweredTemperature<'_>, decided: Decided)
where
    T: oer_portable_clock::Timer
        + oer_portable_settle::SettleCounter
        + oer_portable_clock::Clock
        + WaitTally,
{
    let Err(_failure) = oer_chips_esp32s31_radio_phy::track(open, sensor, NoopPhyTargetObserver, decided) else {
        return;
    };
    #[cfg(ui_reject)]
    let _ = open.state(); // ui-error: E0382
}
