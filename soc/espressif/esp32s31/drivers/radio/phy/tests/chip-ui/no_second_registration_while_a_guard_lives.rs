#![no_std]
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::ChipPlacement;
use oer_soc_espressif_esp32s31_drivers_temperature_sensor::Settled;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    NoopPhyObserver, PhyPlace, wait::WaitTally,
};

/// The guard holds the place's borrow: while it lives the place gives no
/// second registration, which is the proof that a registration begins
/// from a PHY taken down.
pub async fn again<'a, T>(
    place: &mut PhyPlace<'a, T>,
    sensor: Settled<'_, '_, ChipPlacement, T>,
    another: Settled<'_, '_, ChipPlacement, T>,
)
where
    T: oer_portable_time_contracts_clock::Timer
        + oer_portable_time_contracts_settle::SettleCounter
        + oer_portable_time_contracts_clock::Clock
        + WaitTally,
{
    let Ok(phy) =
        oer_soc_espressif_esp32s31_drivers_radio_phy::register(&mut *place, sensor, NoopPhyObserver).await
    else {
        return;
    };
    #[cfg(ui_reject)]
    let _again = oer_soc_espressif_esp32s31_drivers_radio_phy::register(
        &mut *place, // ui-error: E0499
        another,
        NoopPhyObserver,
    );
    #[cfg(not(ui_reject))]
    let _ = another;
    let _ = phy.state();
}
