#![no_std]
use oer_soc_espressif_family_interrupt_table::{Controller, NoBindings};
use oer_soc_espressif_family_platform_runtime::Adopted;

pub fn publish<H, C: Controller>(hardware: H, interrupts: Adopted<C, NoBindings>) {
    #[cfg(ui_reject)]
    let _ready = oer_soc_espressif_family_platform_runtime::adoption::Runtime { hardware, interrupts }; // ui-error: E0451
    #[cfg(not(ui_reject))]
    let _unpublished = (hardware, interrupts);
}
