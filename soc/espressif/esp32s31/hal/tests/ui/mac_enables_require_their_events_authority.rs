#![no_std]
use oer_soc_espressif_esp32s31_hal::peripherals::timg0_alarm::Timg0AlarmInterrupt;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::init::MAC_STATION_INTERRUPT_MASK;
use oer_soc_espressif_esp32s31_hal::system::owner::{MacInterruptEnableRegisters, MacInterruptEventRegisters};
use oer_soc_espressif_family_platform_interrupt_table::Silent;

// The enable word as the root gives it masks only; it publishes a mask
// with the authority of the MAC bank's events, not another part's.
pub fn enable(
    mut masked: MacInterruptEnableRegisters,
    _own: &Silent<MacInterruptEventRegisters>,
    _other: &Silent<Timg0AlarmInterrupt>,
) {
    masked.mask_all_mac_interrupts();
    #[cfg(ui_reject)]
    masked.publish_mac_interrupt_mask(MAC_STATION_INTERRUPT_MASK); // ui-error: E0599
    #[cfg(ui_reject)]
    let _enable = masked.with_events(_other); // ui-error: E0277
    #[cfg(not(ui_reject))]
    let mut enable = masked.with_events(_own);
    #[cfg(not(ui_reject))]
    enable.publish_mac_interrupt_mask(MAC_STATION_INTERRUPT_MASK);
}
