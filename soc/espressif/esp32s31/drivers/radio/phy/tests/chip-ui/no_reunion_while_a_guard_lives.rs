#![no_std]
use core::mem::MaybeUninit;
use oer_soc_espressif_esp32s31_hal::radio::domain::RadioDomain;
use oer_soc_espressif_esp32s31_hal::system::root::{ProtocolPartitions, RadioHardware};
use oer_soc_espressif_esp32s31_drivers_temperature_sensor::TemperatureSensor;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    NoopPhyObserver, PhyPlace, wait::WaitTally,
};
use oer_portable_memory_placement::Occupied;

pub async fn reunite<T>(
    timer: &T,
    mut shared: Occupied<'_, RadioDomain>,
    mut partitions: ProtocolPartitions,
) where
    T: oer_portable_time_contracts_clock::Timer
        + oer_portable_time_contracts_settle::SettleCounter
        + oer_portable_time_contracts_clock::Clock
        + WaitTally,
{
    let mut sensor = TemperatureSensor::take(&mut partitions.sensor, &mut partitions.sar);
    let mut powered = sensor.power_on_for_registration(|| {}, timer);
    let settled = powered.settled(timer).await;
    let mut slot = MaybeUninit::uninit();
    let place = PhyPlace::<_>::place(
        &mut slot,
        &mut shared,
        &mut partitions.phy,
        &mut partitions.analog,
        timer,
    );
    let Ok(phy) =
        oer_soc_espressif_esp32s31_drivers_radio_phy::register(place, settled, NoopPhyObserver).await
    else {
        return;
    };
    #[cfg(ui_reject)]
    let _hardware = RadioHardware::reunite(
        shared,     // ui-error: E0505
        partitions, // ui-error: E0505
    );
    let _ = phy.state();
}
