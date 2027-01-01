use oer_soc_espressif_esp32s31_hal::{
    system::cores::{Cores, LaunchPermit, SecondaryEntry, SecondaryHart},
    system::platform::core_control::CoreControlRegisters,
};

pub fn start(cores: &mut Cores, permit: LaunchPermit, entry: SecondaryEntry) {
    let _ = cores.start_secondary(permit, entry);
    #[cfg(ui_reject)]
    let _ = cores.start_secondary(permit, entry); // ui-error: E0382
}

#[cfg(ui_reject)]
pub fn forge(
    peripherals: oer_soc_espressif_esp32s31_pac::ownership::SecondaryLaunchPeripherals,
    clic: oer_soc_espressif_esp32s31_pac::clic::Clic<1>,
    observer: oer_soc_espressif_esp32s31_pac::clic::ClicObserver<1>,
    pending: &'static oer_soc_espressif_esp32s31_pac::clic::ClicPending<1>,
    enables: &'static oer_soc_espressif_esp32s31_pac::clic::ClicEnables<1>,
    monitor: oer_soc_espressif_esp32s31_hal::peripherals::bus_monitor::BusMonitor,
) -> LaunchPermit {
    LaunchPermit::new(peripherals, clic, observer, pending, enables, monitor) // ui-error: E0624
}

pub fn containment(registers: &mut CoreControlRegisters, hart: SecondaryHart) {
    #[cfg(ui_reject)]
    registers.release_reset(hart); // ui-error: E0624
    #[cfg(not(ui_reject))]
    registers.hold(hart);
}
