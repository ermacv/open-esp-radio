#![no_std]

use oer_soc_espressif_esp32s31_hal::system::{radio_parts::RadioParts, root::Root};

pub fn install(root: Root) -> Result<RadioParts, oer_soc_espressif_family_boot::adoption::NoSlowClock> {
    // The arming step is the composition's; this case never reaches it.
    let radio = oer_soc_espressif_family_boot::adoption::initialize(root.into_runtime(oer_soc_espressif_family_drivers_usb_serial_jtag::early::Speaks::alone(0), 0..0), |_| loop {})?.hardware.radio;
    #[cfg(ui_reject)]
    let _again = root.into_runtime(oer_soc_espressif_family_drivers_usb_serial_jtag::early::Speaks::alone(0), 0..0); // ui-error: E0382
    Ok(radio)
}
