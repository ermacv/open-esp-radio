//! The boot's stage word ([`oer_soc_espressif_family_starts::stage`])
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
//! ([`oer_soc_espressif_family_starts::words`]): the number it raises and
//! the stage it found are its own words, which the runtime reads, and so are the slow
//! clock's rate that it measured, where the PSRAM is read, and the step and the reason of a
//! start that refused.

use oer_portable_memory_placement::retained::RetainedCell;
use oer_protocols_host_link_line::text;
use oer_protocols_host_link_wire::{Before, Table, Text};
use oer_soc_espressif_family_boot::slow_clock::SlowClockRate;
use oer_soc_espressif_family_starts::{
    stage::BootStage,
    words::{self, Start, Stood},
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
    /// Its word, as the first line of a start says it.
    pub fn text(self) -> Text {
        match self {
            Self::Reached(stage) => text(stage),
            Self::NoRecord => text!("none"),
            Self::Unread => text!("unread"),
        }
    }
}

/// The word of `stage` in a line of the bootstrap's.
pub fn text(stage: BootStage) -> Text {
    match stage {
        BootStage::Start => text!("START"),
        BootStage::Brownout => text!("BROWNOUT"),
        BootStage::Init => text!("INIT"),
        BootStage::Psram => text!("PSRAM"),
        BootStage::DestinationCrc => text!("DESTINATION_CRC"),
        BootStage::FlashTuned => text!("FLASH_TUNED"),
        BootStage::Handoff => text!("HANDOFF"),
        BootStage::RuntimeEntered => text!("RUNTIME"),
        BootStage::WideResetAsked => text!("WIDE_RESET_ASKED"),
        BootStage::PsramSleepAsked => text!("PSRAM_SLEEP_ASKED"),
        BootStage::PsramCutAsked => text!("PSRAM_CUT_ASKED"),
    }
}

/// The program before this start asked for the widest reset, and is answered: the word says
/// [`BootStage::RuntimeEntered`] again.
pub struct WideResetAsked(());

/// Take the request of the program that ended before this start, if it made one. The start
/// that takes it resets the chip and is no start of the count, so the next one reads that
/// program's end as the last.
pub fn asked() -> Option<WideResetAsked> {
    match previous() {
        Previous::Reached(BootStage::WideResetAsked) => {
            reached(BootStage::RuntimeEntered);
            Some(WideResetAsked(()))
        }
        Previous::Reached(_) | Previous::NoRecord | Previous::Unread => None,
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

/// Why the start before this one refused; none where it did not. It is asked behind
/// [`count`], by whose number the last one is known.
pub fn last_refused() -> Option<words::Refused> {
    let held = STARTS.try_lock()?;
    oer_portable_machine_mmio::read_volatile(&*held).last_refused()
}

/// Leave the next start the `step` that refuses this one and the `reason`, both of the
/// `texts`.
pub fn refuse(texts: Table, step: Text, reason: Text) {
    if let Some(mut held) = STARTS.try_lock() {
        let words = oer_portable_machine_mmio::read_volatile(&*held).refused_with(words::Refused {
            table: texts.0,
            step: step.number(),
            reason: reason.number(),
        });
        // Volatile: the next start reads the words, nothing here does.
        oer_portable_machine_mmio::write_volatile(&mut *held, words);
    }
}

/// Count this start, which found `previous` and where each hart `stood`: its number, for the bootstrap to print. It
/// comes as soon as nobody else writes this memory, once the core beside the harts is held:
/// a boot that fails anywhere after it is counted.
pub fn count(previous: Previous, stood: Stood) -> Option<Start> {
    let found = match previous {
        Previous::Reached(stage) => Some(stage),
        Previous::NoRecord | Previous::Unread => None,
    };
    let mut held = STARTS.try_lock()?;
    let words = oer_portable_machine_mmio::read_volatile(&*held).started(found, stood);
    // Volatile: the words are read after a reset or by the runtime, never later here.
    oer_portable_machine_mmio::write_volatile(&mut *held, words);
    words.number()
}

/// Hand the slow clock's measured `rate` on to the runtime.
pub fn slow_clock(rate: SlowClockRate) {
    hand_on(&STARTS, rate);
}

fn hand_on(starts: &RetainedCell<words::StartWords>, rate: SlowClockRate) {
    if let Some(mut held) = starts.try_lock() {
        let words = oer_portable_machine_mmio::read_volatile(&*held).measured(rate.rate().get());
        // Volatile: the runtime reads the words, nothing here does.
        oer_portable_machine_mmio::write_volatile(&mut *held, words);
    }
}

/// Hand on what this start found of the PSRAM's read point: to the runtime, or, where the
/// start ends on it, to a host that asks the board why it stays dark.
pub fn psram_read(found: words::PsramRead) {
    told(&STARTS, found);
}

fn told(starts: &RetainedCell<words::StartWords>, found: words::PsramRead) {
    if let Some(mut held) = starts.try_lock() {
        let words = oer_portable_machine_mmio::read_volatile(&*held).searched(found);
        // Volatile: the runtime or a host reads the words, nothing here does.
        oer_portable_machine_mmio::write_volatile(&mut *held, words);
    }
}

/// MEASURE: leave the program the word `at` of what this start saw.
pub fn saw(at: usize, word: u32) {
    if let Some(mut held) = STARTS.try_lock() {
        let words = oer_portable_machine_mmio::read_volatile(&*held).seeing(at, word);
        oer_portable_machine_mmio::write_volatile(&mut *held, words);
    }
}

/// Leave the program what this bootstrap said: the name of its `texts`, and what the start's
/// sequence of frames goes on from.
pub fn said(texts: Table, before: Before) {
    if let Some(mut held) = STARTS.try_lock() {
        let words = oer_portable_machine_mmio::read_volatile(&*held).said(words::Spoken {
            table: texts.0,
            next: before.next,
            lost: u16::try_from(before.lost).unwrap_or(u16::MAX),
        });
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
    use oer_protocols_host_link_line::text;

    use super::{Previous, Table, asked, count, last_refused, previous, reached, refuse, words};
    use oer_soc_espressif_family_starts::stage::BootStage;

    #[test]
    fn the_word_keeps_the_last_stage_written_and_names_it() {
        reached(BootStage::Psram);
        assert_eq!(previous(), Previous::Reached(BootStage::Psram));
        assert_eq!(previous().text(), text!("PSRAM"));
        reached(BootStage::Handoff);
        assert_eq!(previous().text(), text!("HANDOFF"));
        assert_eq!(Previous::NoRecord.text(), text!("none"));
        // In one test, since the word is one: a request is taken once, and leaves the end
        // of the program that made it to be read.
        assert!(asked().is_none());
        reached(BootStage::WideResetAsked);
        assert!(asked().is_some());
        assert_eq!(previous(), Previous::Reached(BootStage::RuntimeEntered));
        assert!(asked().is_none());
    }

    #[test]
    fn the_measured_rate_goes_beside_the_start_s_number() {
        use oer_portable_values_bounded::bits::U32;
        use oer_portable_values_counter::Hertz;
        use oer_soc_espressif_family_boot::slow_clock::SlowClockRate;
        use oer_soc_espressif_family_starts::words;
        oer_soc_espressif_family_contracts_layout::retained_static! {
            static KEPT: words::StartWords;
        }
        *KEPT.try_lock().unwrap() = words::StartWords::NONE.started(Some(BootStage::Psram), [3, 4]);
        let rate = SlowClockRate::counted(
            Hertz::constant::<40_000_000>(),
            oer_soc_espressif_family_boot::slow_clock::Counted {
                slow: U32::<15>::constant::<1024>(),
                crystal: U32::<25>::constant::<268_966>(),
            },
        )
        .unwrap();
        super::hand_on(&KEPT, rate);
        let words = *KEPT.try_lock().unwrap();
        assert_eq!(words.slow_clock_hertz(), Some(152_286));
        assert_eq!(words.number(), Some(super::Start::FIRST));
        assert_eq!(words.found(), Some(BootStage::Psram));
        assert_eq!(words.stood(), [3, 4]);
        let found = words::PsramRead::Nowhere { sensor: 69 };
        super::told(&KEPT, found);
        let words = *KEPT.try_lock().unwrap();
        assert_eq!(words.psram_read(), Some(found));
        assert_eq!(words.slow_clock_hertz(), Some(152_286));
    }

    #[test]
    fn each_start_is_counted_whatever_it_found() {
        let numbers = [
            Previous::NoRecord,
            Previous::Reached(BootStage::Psram),
            Previous::Unread,
        ]
        .map(|found| count(found, [0; 2]).map(super::Start::get));
        assert_eq!(numbers, [Some(1), Some(2), Some(3)]);
        // In one test, since the words are one: a refusal is there for the next start alone.
        assert_eq!(last_refused(), None);
        refuse(Table(7), text!("flash"), text!("flash-busy"));
        count(Previous::Reached(BootStage::Brownout), [0; 2]);
        let why = words::Refused {
            table: 7,
            step: text!("flash").number(),
            reason: text!("flash-busy").number(),
        };
        assert_eq!(last_refused(), Some(why));
        count(Previous::Reached(BootStage::RuntimeEntered), [0; 2]);
        assert_eq!(last_refused(), None);
    }
}
