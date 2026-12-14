#![no_std]
use oer_chips_esp32s31_hal::peripherals::temperature_sensor::PoweredTemperature;
use oer_chips_esp32s31_hal::radio::phy::registers::AnalogBus;
use core::mem::MaybeUninit;
use oer_chips_esp32s31_hal::radio::domain::{ChipPhy, PhyStateRight, RadioDomain};
use oer_chips_esp32s31_hal::radio::ieee80211::client::WifiClocked;
use oer_chips_esp32s31_radio_phy::{
    NoopPhyTargetObserver, PhyState, RomShortDelay, executor::wait::WaitTally,
};

pub async fn beside<'a, T>(
    timer: &'a T,
    radio: &'a mut RadioDomain,
    right: &'a mut PhyStateRight<ChipPhy>,
    bus: &'a mut AnalogBus,
    sensor: &PoweredTemperature<'_>,
    memory: &'a mut MaybeUninit<PhyState>,
    clocked: &mut WifiClocked,
) where
    T: oer_portable_clock::Timer
        + oer_portable_settle::SettleCounter
        + oer_portable_clock::Clock
        + WaitTally,
{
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
    let mut open = registered.open;
    let mut other = ();
    #[cfg(ui_reject)]
    let _channel = clocked.channel_hal(&mut other, open.radio()); // ui-error: E0061
    let _ = (&mut other, &mut *clocked, open.radio());
}
