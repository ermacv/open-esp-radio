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
//!
//! Beside it the bootstrap counts the starts
//! ([`oer_soc_espressif_family_contracts_layout::starts`]): the number it raises and
//! the stage it found are its own words, which the runtime reads, and so is the slow
//! clock's rate that it measured.

use oer_portable_memory_placement::retained::RetainedCell;
use oer_soc_espressif_family_boot::slow_clock::SlowClockRate;
use oer_soc_espressif_family_contracts_layout::{
    boot_stage::BootStage,
    starts::{self, Start},
};

oer_soc_espressif_family_contracts_layout::retained_static! {
    static WORD: boot stage;
}
oer_soc_espressif_family_contracts_layout::retained_static! {
    static STARTS: start words;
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

/// Count this start, which found `previous`: its number, for the bootstrap to print. It
/// comes as soon as nobody else writes this memory, once the core beside the harts is held:
/// a boot that fails anywhere after it is counted.
pub fn count(previous: Previous) -> Option<Start> {
    let found = match previous {
        Previous::Reached(stage) => Some(stage),
        Previous::NoRecord | Previous::Unread => None,
    };
    let mut held = STARTS.try_lock()?;
    let words = starts::started(oer_portable_machine_mmio::read_volatile(&*held), found);
    // Volatile: the words are read after a reset or by the runtime, never later here.
    oer_portable_machine_mmio::write_volatile(&mut *held, words);
    starts::number(words)
}

/// Hand the slow clock's measured `rate` on to the runtime.
pub fn slow_clock(rate: SlowClockRate) {
    hand_on(&STARTS, rate);
}

fn hand_on(starts: &RetainedCell<starts::StartWords>, rate: SlowClockRate) {
    if let Some(mut held) = starts.try_lock() {
        let words = starts::measured(
            oer_portable_machine_mmio::read_volatile(&*held),
            rate.rate().get(),
        );
        // Volatile: the runtime reads the words, nothing here does.
        oer_portable_machine_mmio::write_volatile(&mut *held, words);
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
    use super::{Previous, count, previous, reached};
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

    #[test]
    fn the_measured_rate_goes_beside_the_start_s_number() {
        use oer_portable_values_bounded::bits::U32;
        use oer_portable_values_counter::Hertz;
        use oer_soc_espressif_family_boot::slow_clock::SlowClockRate;
        use oer_soc_espressif_family_contracts_layout::starts;
        oer_soc_espressif_family_contracts_layout::retained_static! {
            static KEPT: [u32; 5];
        }
        *KEPT.try_lock().unwrap() = starts::started([0; 5], Some(BootStage::Psram));
        let rate = SlowClockRate::counted(
            Hertz::constant::<40_000_000>(),
            U32::<15>::constant::<1024>(),
            U32::<25>::constant::<268_966>(),
        )
        .unwrap();
        super::hand_on(&KEPT, rate);
        let words = *KEPT.try_lock().unwrap();
        assert_eq!(starts::slow_clock_hertz(words), Some(152_286));
        assert_eq!(starts::number(words), Some(super::Start::FIRST));
        assert_eq!(starts::found(words), Some(BootStage::Psram));
    }

    #[test]
    fn each_start_is_counted_whatever_it_found() {
        let numbers = [
            Previous::NoRecord,
            Previous::Reached(BootStage::Psram),
            Previous::Unread,
        ]
        .map(|found| count(found).map(super::Start::get));
        assert_eq!(numbers, [Some(1), Some(2), Some(3)]);
    }
}
