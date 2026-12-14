#![no_std]
use oer_chips_esp32s31_hal::peripherals::temperature_sensor::PoweredTemperature;
use oer_chips_esp32s31_radio_phy::{
    NoopPhyTargetObserver, PhyPlace, RomShortDelay, executor::wait::WaitTally,
};

/// The guard holds the place's borrow: while it lives the place gives no
/// second registration, which is the proof that a registration begins
/// from a PHY taken down.
pub async fn again<'a, T>(place: &mut PhyPlace<'a, T, RomShortDelay>, sensor: &PoweredTemperature<'_>)
where
    T: oer_portable_clock::Timer
        + oer_portable_settle::SettleCounter
        + oer_portable_clock::Clock
        + WaitTally,
{
    let Ok(registered) =
        oer_chips_esp32s31_radio_phy::register(&mut *place, sensor, NoopPhyTargetObserver).await
    else {
        return;
    };
    let open = registered.open;
    #[cfg(ui_reject)]
    let _again = oer_chips_esp32s31_radio_phy::register(
        &mut *place, // ui-error: E0499
        sensor,
        NoopPhyTargetObserver,
    );
    let _ = open.state();
}
