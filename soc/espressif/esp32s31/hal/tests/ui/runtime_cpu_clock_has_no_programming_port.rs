#![no_std]
use oer_soc_espressif_esp32s31_hal::system::root::Root;

pub fn split(root: Root) {
    let clock = root.into_runtime().cpu_clock;
    // The runtime's reader holds the keeper's device and gives none of its
    // writing atoms.
    #[cfg(ui_reject)]
    clock.clocks.stage(); // ui-error: E0616
    #[cfg(not(ui_reject))]
    let _read_only = clock;
}
