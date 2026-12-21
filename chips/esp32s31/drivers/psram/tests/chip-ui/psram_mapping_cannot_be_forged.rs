#![no_std]
use oer_chips_esp32s31_ip_memspi2_block::PsramMmu;
use oer_chips_family_boot::{mmu::MappedRange, psram::MappedPsram};

pub fn loan(owner: PsramMmu, observed: MappedRange) {
    // Only the family's mapping makes the witness: an owner and a copied
    // range do not.
    #[cfg(ui_reject)]
    let _mapped = MappedPsram { registers: owner, mapped: observed }; // ui-error: E0451
    #[cfg(not(ui_reject))]
    let _ = (owner, observed);
}
