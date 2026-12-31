#![no_std]
use oer_soc_espressif_family_interrupt_table::{Controller, NoBindings, Router};
use oer_soc_espressif_family_platform_runtime::Adopted;

/// Only the boot hart's hand-over makes one.
pub fn publish<C: Controller>(router: Router<C, 0, NoBindings>) {
    #[cfg(ui_reject)]
    let _ready = Adopted { router }; // ui-error: E0451
    #[cfg(not(ui_reject))]
    let _unpublished: (_, Option<Adopted<C, NoBindings>>) = (router, None);
}
