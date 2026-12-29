#![no_std]

use oer_soc_espressif_esp32s31_hal::{radio::partitions::RadioHardware, system::root::Root};

pub fn install(root: Root) -> Result<RadioHardware, oer_soc_espressif_family_boot::adoption::NoSlowClock> {
    // The arming step is the composition's; this case never reaches it.
    let radio = oer_soc_espressif_family_boot::adoption::initialize(root.into_runtime(oer_soc_espressif_family_drivers_usb_serial_jtag::early::Speaks::alone(0), 0..0), |_| loop {})?.hardware.radio;
    #[cfg(ui_reject)]
    let _again = root.into_runtime(oer_soc_espressif_family_drivers_usb_serial_jtag::early::Speaks::alone(0), 0..0); // ui-error: E0382
    Ok(radio)
}
