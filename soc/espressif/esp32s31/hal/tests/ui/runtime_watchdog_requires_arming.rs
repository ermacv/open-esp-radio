#![no_std]
use oer_soc_espressif_esp32s31_hal::system::root::Root;

pub fn split(root: Root) {
    let owners = root.into_runtime(oer_soc_espressif_family_drivers_usb_serial_jtag::early::Speaks::alone(0), 0..0);
    #[cfg(ui_reject)]
    let _armed: oer_soc_espressif_esp32s31_ip_lp_wdt_block::ArmedRtcWatchdog = owners.watchdogs.rtc; // ui-error: E0308
    #[cfg(not(ui_reject))]
    let _unstarted = owners.watchdogs.rtc;
}
