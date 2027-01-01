//! The boot's stage word: the last stage a boot reached, in reset-retained
//! memory at the chip's fixed address (`LAYOUT.boot_stage_word`, from the
//! chip's facts), so that a board that stopped says where, also to a
//! debugger after the console fell silent.
//!
//! Two writers take turns on the word: the bootstrap, stage by stage until
//! it hands off, then the runtime, once it has entered. Its readers are the
//! bootstrap, which prints the word of the previous boot before its first
//! write, and the host, which reads it through the board's JTAG. Each one
//! names a stage by this one definition.

/// The tag in the word's upper half that tells a stage written by a boot
/// from what memory held without one (garbage after power-on).
const TAG: u32 = 0xb007_0000;

/// A stage of the boot, in the order a boot reaches them; the last is a request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BootStage {
    /// The bootstrap started on the boot hart.
    Start,
    /// The brownout detector is set.
    Brownout,
    /// The clocks, the cache and the flash are initialized.
    Init,
    /// The flash timing is tuned.
    FlashTuned,
    /// The PSRAM answered its probe.
    Psram,
    /// The payload copied to PSRAM matched its checksum.
    DestinationCrc,
    /// The bootstrap enters the runtime.
    Handoff,
    /// The runtime has entered.
    RuntimeEntered,
    /// The program ended by a failure whose row asks for the widest reset, and leaves that to
    /// the next start. That start puts [`Self::RuntimeEntered`] back, by which the one after it reads
    /// this program's end, and is not counted.
    WideResetAsked,
    /// MEASURE: the program asks the next bootstrap to put the PSRAM to half sleep and back.
    PsramSleepAsked,
    /// MEASURE: to take the PSRAM down, its supply too, and bring it up again.
    PsramCutAsked,
}

impl BootStage {
    /// The stage's code in the word's lower half. It is the stage's for good and says no order,
    /// so that a start reads the word of an older image right. Five was the flash's own checksum,
    /// a stage that is gone.
    const fn code(self) -> u32 {
        match self {
            Self::Start => 1,
            Self::Brownout => 2,
            Self::Init => 3,
            Self::Psram => 4,
            Self::DestinationCrc => 6,
            Self::FlashTuned => 7,
            Self::Handoff => 8,
            Self::RuntimeEntered => 9,
            Self::WideResetAsked => 10,
            Self::PsramSleepAsked => 11,
            Self::PsramCutAsked => 12,
        }
    }

    /// The word a writer stores for the stage.
    pub const fn word(self) -> u32 {
        TAG | self.code()
    }

    /// The stage's name, as the host prints it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Start => "START",
            Self::Brownout => "BROWNOUT",
            Self::Init => "INIT",
            Self::Psram => "PSRAM",
            Self::DestinationCrc => "DESTINATION_CRC",
            Self::FlashTuned => "FLASH_TUNED",
            Self::Handoff => "HANDOFF",
            Self::RuntimeEntered => "RUNTIME",
            Self::WideResetAsked => "WIDE_RESET_ASKED",
            Self::PsramSleepAsked => "PSRAM_SLEEP_ASKED",
            Self::PsramCutAsked => "PSRAM_CUT_ASKED",
        }
    }

    /// The stage `word` records, or none when it holds no record: a word
    /// that is not one stage's whole [`Self::word`], tag included. Garbage
    /// is never a stage.
    pub const fn read(word: u32) -> Option<Self> {
        Some(match word ^ TAG {
            1 => Self::Start,
            2 => Self::Brownout,
            3 => Self::Init,
            4 => Self::Psram,
            6 => Self::DestinationCrc,
            7 => Self::FlashTuned,
            8 => Self::Handoff,
            9 => Self::RuntimeEntered,
            10 => Self::WideResetAsked,
            11 => Self::PsramSleepAsked,
            12 => Self::PsramCutAsked,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::BootStage;

    /// Every stage, in order.
    const STAGES: [BootStage; 9] = [
        BootStage::Start,
        BootStage::Brownout,
        BootStage::Init,
        BootStage::FlashTuned,
        BootStage::Psram,
        BootStage::DestinationCrc,
        BootStage::Handoff,
        BootStage::RuntimeEntered,
        BootStage::WideResetAsked,
    ];

    #[test]
    fn each_stage_reads_back_from_its_word_and_no_two_share_a_word_or_a_name() {
        for (index, stage) in STAGES.iter().enumerate() {
            assert_eq!(BootStage::read(stage.word()), Some(*stage));
            for other in &STAGES[index + 1..] {
                assert_ne!(stage.word(), other.word());
                assert_ne!(stage.name(), other.name());
            }
        }
    }

    #[test]
    fn a_word_without_the_tag_or_with_an_unknown_code_is_no_record() {
        for word in [
            0,
            u32::MAX,
            0x0000_0001,
            0xb006_0001,
            0xb007_0000,
            0xb007_000b,
            0xb007_0101,
            0xdead_beef,
        ] {
            assert_eq!(BootStage::read(word), None, "{word:#010x}");
        }
    }

    #[test]
    fn the_stages_are_in_the_order_a_boot_reaches_them() {
        assert_eq!(
            STAGES.map(BootStage::name),
            [
                "START",
                "BROWNOUT",
                "INIT",
                "FLASH_TUNED",
                "PSRAM",
                "DESTINATION_CRC",
                "HANDOFF",
                "RUNTIME",
                "WIDE_RESET_ASKED"
            ]
        );
    }
}
