use oer_soc_espressif_esp32s31_platform::{cores::{Cores, LaunchPermit, SecondaryEntry, SecondaryHart}, core_control::CoreControlRegisters};

pub fn start(cores: &mut Cores, permit: LaunchPermit, entry: SecondaryEntry) {
    let _ = cores.start_secondary(permit, entry);
    #[cfg(ui_reject)]
    let _ = cores.start_secondary(permit, entry); // ui-error: E0382
}

pub fn containment(registers: &mut CoreControlRegisters, hart: SecondaryHart) {
    #[cfg(ui_reject)]
    registers.release_reset(hart); // ui-error: E0624
    #[cfg(not(ui_reject))]
    registers.hold(hart);
}
