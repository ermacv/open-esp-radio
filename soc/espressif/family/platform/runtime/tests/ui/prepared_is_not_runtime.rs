#![no_std]
use oer_soc_espressif_family_platform_runtime::adoption::{Binding, Prepared};

pub fn publish<B: Binding>(prepared: Prepared<B>) {
    #[cfg(ui_reject)]
    let _ready: oer_soc_espressif_family_platform_runtime::adoption::Runtime<B::Hardware, B::Controller, oer_soc_espressif_family_platform_interrupt_table::NoBindings, ()> = prepared; // ui-error: E0308
    #[cfg(not(ui_reject))]
    let _prepared = prepared;
}
