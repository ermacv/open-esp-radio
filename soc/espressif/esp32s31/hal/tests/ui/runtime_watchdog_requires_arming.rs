#![no_std]
use oer_soc_espressif_esp32s31_hal::system::root::Root;
use oer_soc_espressif_family_drivers_usb_serial_jtag::early::Speaks;

/// The split's watchdogs go to the arming step alone, and the devices come behind it.
pub fn starts(root: Root) {
    let unadopted = root.into_runtime(Speaks::alone(0), 0..0);
    #[cfg(ui_reject)]
    let _unarmed = unadopted.watchdogs; // ui-error: E0616
    #[cfg(not(ui_reject))]
    let _unstarted = unadopted;
}
