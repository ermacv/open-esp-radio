#![no_std]
use oer_soc_espressif_esp32s31_hal::system::root::Root;

pub fn moves(root: Root) -> Result<(), oer_soc_espressif_family_boot::adoption::NoSlowClock> {
    let hardware = oer_soc_espressif_family_boot::adoption::initialize(root.into_runtime(0), |_| loop {})?.hardware;
    // The tree is the bootstrap's to move: a program gives its shares out, and that is all.
    #[cfg(ui_reject)]
    let _tree = hardware.clocks.tree; // ui-error: E0616
    #[cfg(not(ui_reject))]
    let _shares = hardware.clocks.running();
    Ok(())
}
