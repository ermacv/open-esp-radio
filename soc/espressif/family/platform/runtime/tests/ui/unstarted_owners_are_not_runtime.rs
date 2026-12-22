#![no_std]
use oer_soc_espressif_family_boot::adoption::{Owners, Port};
use oer_soc_espressif_family_platform_interrupt_table::Controller;

pub fn publish<P: Port, C: Controller>(owners: Owners<P>) {
    #[cfg(ui_reject)]
    let _ready: oer_soc_espressif_family_platform_runtime::adoption::Runtime<P::Output, C, oer_soc_espressif_family_platform_interrupt_table::NoBindings, ()> = owners; // ui-error: E0308
    #[cfg(not(ui_reject))]
    let _unstarted = owners;
}
