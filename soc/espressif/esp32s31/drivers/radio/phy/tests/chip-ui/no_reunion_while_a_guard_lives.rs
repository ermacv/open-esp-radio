#![no_std]
use core::mem::MaybeUninit;
use oer_soc_espressif_esp32s31_drivers_radio_clocks::RadioClocks;
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::{
    SensorPlacement, SensorSupply, ShutSensor,
};
use oer_ip_espressif_tsens_driver::TemperatureSensor;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    NoopPhyObserver, PhyPlace, registers::PhyRegisters, wait::WaitTally,
};

pub async fn reunite<T>(
    timer: &T,
    clocks: &mut RadioClocks,
    mut registers: PhyRegisters,
    (mut sensor, mut supply): (ShutSensor<SensorPlacement>, SensorSupply),
) where
    T: oer_portable_time_contracts_clock::Timer
        + oer_portable_time_contracts_settle::SettleCounter
        + oer_portable_time_contracts_clock::Clock
        + WaitTally,
{
    let mut sensor = TemperatureSensor::take(&mut sensor, &mut supply);
    let mut powered = sensor.power_on(|| {}, timer);
    let settled = powered.settled(timer).await;
    let mut slot = MaybeUninit::uninit();
    let place = PhyPlace::<_>::place(
        &mut slot,
        clocks,
        &mut registers,
        timer,
    );
    let Ok(phy) =
        oer_soc_espressif_esp32s31_drivers_radio_phy::register(place, settled, NoopPhyObserver).await
    else {
        return;
    };
    #[cfg(ui_reject)]
    let _partition = registers.into_partition(); // ui-error: E0505
    let _ = phy.state();
}
