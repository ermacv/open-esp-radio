#![no_std]

use oer_chips_esp32s31_hal::system::root::{RadioHardware, Root};

pub fn install(root: Root) -> Result<RadioHardware, oer_chips_family_boot::adoption::InitError> {
    // The arming step is the composition's; this case never reaches it.
    let radio = oer_chips_family_boot::adoption::initialize(root.into_runtime(), |_| loop {})?.hardware.radio;
    #[cfg(ui_reject)]
    let _again = root.into_runtime(); // ui-error: E0382
    Ok(radio)
}
