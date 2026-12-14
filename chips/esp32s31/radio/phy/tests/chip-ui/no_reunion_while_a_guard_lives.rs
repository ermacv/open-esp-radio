#![no_std]
use core::mem::MaybeUninit;
use oer_chips_esp32s31_hal::radio::domain::RadioDomain;
use oer_chips_esp32s31_hal::system::root::{ProtocolPartitions, RadioHardware};
use oer_chips_esp32s31_radio_phy::{
    NoopPhyTargetObserver, PhyPlace, RomShortDelay, executor::wait::WaitTally,
};
use oer_portable_memory::Occupied;

pub async fn reunite<T>(
    timer: &T,
    mut shared: Occupied<'_, RadioDomain>,
    mut partitions: ProtocolPartitions,
) where
    T: oer_portable_clock::Timer
        + oer_portable_settle::SettleCounter
        + oer_portable_clock::Clock
        + WaitTally,
{
    let sensor = partitions.sensor.power_on_for_registration(|| {});
    let mut slot = MaybeUninit::uninit();
    let place = PhyPlace::<_, RomShortDelay>::place(
        &mut slot,
        &mut shared,
        &mut partitions.phy,
        &mut partitions.analog,
        timer,
    );
    let Ok(registered) =
        oer_chips_esp32s31_radio_phy::register(place, &sensor, NoopPhyTargetObserver).await
    else {
        return;
    };
    let open = registered.open;
    #[cfg(ui_reject)]
    let _hardware = RadioHardware::reunite(
        shared,     // ui-error: E0505
        partitions, // ui-error: E0505
    );
    let _ = open.state();
}
