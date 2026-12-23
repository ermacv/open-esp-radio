//! The boot's stage word ([`oer_soc_espressif_family_contracts_layout::boot_stage`])
//! as the runtime writes it.
//!
//! Two writers take turns on the one word at the chip's fixed address
//! (`LAYOUT.boot_stage_word`): the bootstrap
//! (`oer_soc_espressif_family_platform_bootstrap::stage_word`), stage by stage until
//! it hands off, then this runtime, once it has entered ([`entered`], from
//! [`entry!`](crate::entry)). Each image has its own cell, which its linker
//! places at that address; neither writes while the other runs.

use oer_soc_espressif_family_contracts_layout::boot_stage::BootStage;

crate::__memory::__retained_static! {
    static WORD: u32,
    in oer_soc_espressif_family_contracts_layout::section!(".retained.boot_stage"),
    held in oer_soc_espressif_family_contracts_layout::section!(".critical.bss", "boot_stage");
}

/// Record that the runtime has entered. [`entry!`](crate::entry) calls it
/// first, on the boot hart, before anything else runs: the cell is free, and
/// a held cell would skip the write.
#[doc(hidden)]
pub fn entered() {
    if let Some(mut word) = WORD.try_lock() {
        // Volatile: this image never reads the word, and a plain store to a
        // static nothing here reads is dropped by the optimizer (seen on
        // the board: the runtime's section linked empty).
        oer_portable_machine_mmio::write_volatile(&mut *word, BootStage::RuntimeEntered.word());
    }
}

#[cfg(test)]
mod tests {
    use oer_soc_espressif_family_contracts_layout::boot_stage::BootStage;

    #[test]
    fn the_runtime_records_that_it_entered() {
        super::entered();
        let word = super::WORD.try_lock().map(|word| *word);
        assert_eq!(
            word.and_then(BootStage::read),
            Some(BootStage::RuntimeEntered)
        );
    }
}
