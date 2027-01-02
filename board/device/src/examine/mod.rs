//! A board that stopped answering, looked at by its JTAG: what each hart does, why the chip last reset and how far its
//! boot came. Nothing is reset, and the chip runs on.

use std::{path::Path, time::Duration};

use oer_board_identity::DeviceId;
use oer_build_chip_boot_chain::second_stage::{self, SecondStage};
use oer_build_chip_profile::{Profile, Tree};
use oer_portable_values_address_space::{Address, Image};
use oer_portable_values_bounded::{Index, Length};
use oer_soc_espressif_family_starts::stage::BootStage;

use crate::openocd::{HartState, HartView, Openocd};

/// How long the look may take.
const LOOK: Duration = Duration::from_secs(20);

/// The words of a chip's memory that an examination reads.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Words {
    /// Where the chip holds why it last reset, which a power cycle reads too.
    pub reset_cause: Option<ResetCauseField>,
    /// The address of the boot's stage word, from the chip's facts.
    pub boot_stage: Option<Address<Image>>,
}

impl Words {
    /// Those of the chip of `profile`, booted by `stage`, whose reset cause is `reset_cause`.
    ///
    /// # Errors
    /// The facts of its memory name no place for the stage word.
    pub fn of(
        profile: &Profile,
        stage: &SecondStage,
        reset_cause: Option<ResetCauseField>,
    ) -> crate::Result<Self> {
        // The boot's stage word lies in the chip's retained memory, below
        // the reserve of the second stage that boots it.
        let boot_stage = match (&profile.facts.memory, &stage.memory) {
            (Some(memory), Some(_)) if memory.retained.is_some() => {
                Some(second_stage::boot_stage_word(memory, stage)?)
            }
            _ => None,
        };
        Ok(Self {
            reset_cause,
            boot_stage,
        })
    }

    /// Those of `chip`, by the facts of the repository at `root`.
    ///
    /// # Errors
    /// The facts could not be read.
    pub fn of_chip(root: &Path, chip: &str) -> crate::Result<Self> {
        let profile = Profile::load(&oer_host_os_files::Host, root, chip)?;
        let mut inputs = oer_host_os_files::inputs::Inputs::default();
        let stage = second_stage::read(
            &mut Tree {
                fs: &oer_host_os_files::Host,
                root,
                inputs: &mut inputs,
            },
            chip,
        )?;
        let reset_cause = profile
            .facts
            .reset_cause
            .as_ref()
            .map(|field| ResetCauseField::resolve(root, chip, field))
            .transpose()?;
        Self::of(&profile, &stage, reset_cause)
    }
}

/// Examine the board `mac`, an attached `chip`, by its JTAG without a reset and without a power
/// cycle: each hart's registers ([`crate::openocd::EXAMINED`]) or why it
/// could not be read, and `words`. The chip runs on after it. For a board that
/// stopped answering, before anything resets it. OpenOCD starts under `parent`.
///
/// # Errors
/// There is no OpenOCD on this computer, or it did not run.
pub fn examine(
    parent: oer_host_os_process::Parent,
    chip: &str,
    mac: &DeviceId,
    words: &Words,
) -> crate::Result<BoardExamination> {
    let openocd = Openocd::locate(parent)?;
    let addresses = words
        .reset_cause
        .as_ref()
        .map(|field| field.address)
        .into_iter()
        .chain(words.boot_stage)
        .collect::<Vec<_>>();
    let examination = openocd.examine(chip, mac.as_ref(), &addresses, LOOK)?;
    let reset_cause = words.reset_cause.as_ref().and_then(|field| {
        examination
            .words
            .iter()
            .find(|(address, _)| *address == field.address)
            .and_then(|(_, word)| word.map(|word| field.cause(word).code))
    });
    let boot_stage = words
        .boot_stage
        .and_then(|address| boot_stage_at(&examination.words, address));
    Ok(BoardExamination {
        harts: examination.harts,
        reset_cause,
        boot_stage,
    })
}

/// What [`examine`] read of a board that stopped answering.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BoardExamination {
    /// Each hart, read or with why it was not.
    pub harts: Vec<HartView>,
    /// The code of the reset cause, when the profile names its field and
    /// the word was read.
    pub reset_cause: Option<u32>,
    /// The boot's stage word, when the chip has one and it was read.
    pub boot_stage: Option<BootStageRead>,
}

/// The boot's stage word as read by the board's JTAG: the raw word and the
/// stage it records, none when it records no stage
/// (`oer_soc_espressif_family_starts::stage`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BootStageRead {
    pub word: u32,
    pub stage: Option<BootStage>,
}

impl BoardExamination {
    /// It as a record: each hart's registers or why it was
    /// not read, the reset cause's code, and the boot's stage word (`word`, and
    /// `stage`, its name or null when the word records no stage), null when
    /// not read.
    pub fn record(&self) -> serde_json::Value {
        let harts = self
            .harts
            .iter()
            .map(|hart| match &hart.state {
                HartState::Examined(registers) => serde_json::json!({
                    "target": hart.target,
                    "registers": registers
                        .iter()
                        .map(|(name, value)| (name.clone(), serde_json::json!(value)))
                        .collect::<serde_json::Map<_, _>>(),
                }),
                HartState::Unexamined(reason) => serde_json::json!({
                    "target": hart.target,
                    "unexamined": reason,
                }),
            })
            .collect::<Vec<_>>();
        let boot_stage = self.boot_stage.map(|read| {
            serde_json::json!({
                "word": format!("{:#010x}", read.word),
                "stage": read.stage.map(|stage| stage.name()),
            })
        });
        serde_json::json!({
            "harts": harts,
            "reset_cause": self.reset_cause,
            "boot_stage": boot_stage,
        })
    }
}

/// The boot's stage word among the `words` an examination read, found at
/// its own `address`: its value and the stage it records, or none when the
/// word was not read.
fn boot_stage_at(
    words: &[(Address<Image>, Option<u32>)],
    address: Address<Image>,
) -> Option<BootStageRead> {
    words
        .iter()
        .find(|(read, _)| *read == address)
        .and_then(|(_, word)| *word)
        .map(|word| BootStageRead {
            word,
            stage: BootStage::read(word),
        })
}

/// Where a chip holds why it last reset: one field of its platform
/// publication, resolved through the binding index, and the code of a
/// power-on reset (the value the chip profile's `[reset-cause]` names).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResetCauseField {
    /// The address of the word holding the field.
    pub address: Address<Image>,
    pub bit_offset: Index<32>,
    pub bit_width: Length<32>,
    pub power_on: u32,
}

impl ResetCauseField {
    /// The field `profile` names (`INSTANCE.REGISTER.FIELD` of the chip
    /// root), from the register model of `chip` in the repository at `root`.
    pub fn resolve(
        root: &std::path::Path,
        chip: &str,
        profile: &oer_build_chip_facts::ResetCause,
    ) -> crate::Result<Self> {
        let loaded = oer_build_registers_model::Chip::load(&oer_host_os_files::Host, root, chip)?;
        Self::of(&loaded.model, profile)
            .map_err(|error| format!("{chip}'s register model: {error}").into())
    }

    fn of(
        model: &oer_build_registers_model::chip_model::ChipModel,
        profile: &oer_build_chip_facts::ResetCause,
    ) -> std::result::Result<Self, String> {
        let (register, _) = profile
            .field
            .rsplit_once('.')
            .ok_or_else(|| format!("`{}` is not INSTANCE.REGISTER.FIELD", profile.field))?;
        let field = model
            .field(&profile.field)
            .ok_or_else(|| format!("no field {}", profile.field))?;
        let address = match model.register(register).map(|register| register.location) {
            Some(oer_build_registers_model::chip_model::Location::Mmio { address }) => {
                Address::of_field("a register", address)
                    .map_err(|_| format!("{register} lies above 4 GiB"))?
            }
            _ => return Err(format!("no MMIO register {register}")),
        };
        let power_on = model
            .field_value(&profile.field, &profile.power_on)
            .ok_or_else(|| format!("{} has no value {}", profile.field, profile.power_on))?;
        Ok(Self {
            address,
            bit_offset: field.low,
            bit_width: field.width,
            power_on,
        })
    }

    /// The reset cause `word`, read at [`Self::address`], holds.
    pub fn cause(&self, word: u32) -> ResetCause {
        let above = 32_u32.saturating_sub(self.bit_width.to_u32());
        let mask = u32::MAX.unbounded_shr(above);
        ResetCause {
            code: (word >> self.bit_offset.to_u32()) & mask,
            power_on: self.power_on,
        }
    }
}

/// A chip's reset cause code, with the code of a power-on reset.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ResetCause {
    pub code: u32,
    power_on: u32,
}

impl ResetCause {
    pub fn power_on(self) -> bool {
        self.code == self.power_on
    }
}

impl std::fmt::Display for ResetCause {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{:#x}", self.code)
    }
}

#[cfg(test)]
mod tests;
