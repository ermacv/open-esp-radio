#![no_std]
use oer_soc_espressif_esp32s31_hal::{system::root::Root, peripherals::aes::AesParts};

pub fn aes(root: Root) -> Result<AesParts, oer_soc_espressif_family_boot::adoption::UnsupportedCpuClock> {
    // The arming step is the composition's; this case never reaches it.
    let runtime = oer_soc_espressif_family_boot::adoption::initialize(root.into_runtime(), |_| loop {})?.hardware;
    let aes = runtime.aes;
    #[cfg(ui_reject)]
    let _again = runtime.aes; // ui-error: E0382
    Ok(aes)
}
