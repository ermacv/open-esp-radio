#![no_std]
use oer_chips_esp32s31_hal::peripherals::temperature_sensor::PoweredTemperature;
use oer_chips_esp32s31_hal::radio::phy::registers::AnalogBus;
use core::mem::MaybeUninit;
use oer_chips_esp32s31_hal::radio::domain::{ChipPhy, PhyStateRight, RadioDomain};
use oer_chips_esp32s31_radio_phy::{
    NoopPhyTargetObserver, PhyState, RomShortDelay, executor::wait::WaitTally,
};

pub async fn after_close<'a, T>(
    timer: &'a T,
    radio: &'a mut RadioDomain,
    right: &'a mut PhyStateRight<ChipPhy>,
    bus: &'a mut AnalogBus,
    sensor: &PoweredTemperature<'_>,
    memory: &'a mut MaybeUninit<PhyState>,
) where
    T: oer_portable_clock::Timer
        + oer_portable_settle::SettleCounter
        + oer_portable_clock::Clock
        + WaitTally,
{
    let mut platform = ();
    let Ok(registered) = oer_chips_esp32s31_radio_phy::register::<_, RomShortDelay, _>(
        timer,
        radio,
        right,
        bus,
        sensor,
        memory,
        NoopPhyTargetObserver,
    )
    .await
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
