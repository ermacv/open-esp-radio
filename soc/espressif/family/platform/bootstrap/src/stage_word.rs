//! The boot's stage word ([`oer_soc_espressif_family_contracts_layout::boot_stage`])
//! as the bootstrap reads and writes it.
//!
//! Two writers take turns on the one word at the chip's fixed address
//! (`LAYOUT.boot_stage_word`): this bootstrap, stage by stage until it hands
//! off, then the runtime (`oer_soc_espressif_family_platform_runtime`), once it has
//! entered. Each image has its own cell, which its linker places at that
//! address; neither writes while the other runs. The bootstrap reads the
//! word of the previous boot before its first write; the host reads it
//! through the board's JTAG.

use oer_soc_espressif_family_contracts_layout::boot_stage::BootStage;

oer_portable_memory_placement::__retained_static! {
    static WORD: u32,
    in oer_soc_espressif_family_contracts_layout::section!(".retained.boot_stage"),
    held in oer_soc_espressif_family_contracts_layout::section!(".critical.bss", "boot_stage");
}

/// What the word held when the bootstrap started.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Previous {
    /// The stage the previous boot reached last.
    Reached(BootStage),
    /// The word held no stage: memory after power-on, or a boot older than
    /// the word.
    NoRecord,
    /// The cell was held, which on the bootstrap's one hart before its first
    /// write no code does.
    Unread,
}

impl Previous {
    /// The name `OER_BOOT bootstrap=START previous=` prints.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Reached(stage) => stage.name(),
            Self::NoRecord => "none",
            Self::Unread => "unread",
        }
    }
}

/// The stage the previous boot left in the word.
pub fn previous() -> Previous {
    match WORD.try_lock() {
        Some(word) => BootStage::read(oer_portable_machine_mmio::read_volatile(&*word))
            .map_or(Previous::NoRecord, Previous::Reached),
        None => Previous::Unread,
    }
}

/// Write `stage` into the word. A held cell, which the bootstrap's one hart
/// never leaves, skips the write.
pub fn reached(stage: BootStage) {
    if let Some(mut word) = WORD.try_lock() {
        // Volatile: the word is read after a reset, never later in this
        // boot, so the optimizer may not drop or merge the stores.
        oer_portable_machine_mmio::write_volatile(&mut *word, stage.word());
    }
}

#[cfg(test)]
mod tests {
    use super::{Previous, previous, reached};
    use oer_soc_espressif_family_contracts_layout::boot_stage::BootStage;

    #[test]
    fn the_word_keeps_the_last_stage_written_and_names_it() {
        reached(BootStage::Psram);
        assert_eq!(previous(), Previous::Reached(BootStage::Psram));
        assert_eq!(previous().name(), "PSRAM");
        reached(BootStage::Handoff);
        assert_eq!(previous().name(), "HANDOFF");
        assert_eq!(Previous::NoRecord.name(), "none");
    }
}
