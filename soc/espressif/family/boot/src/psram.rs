//! The PSRAM's failure and its supply, as the boot reports them. The bring-up, the mapping
//! and the loan are each chip's driver's (on the S31,
//! `oer-soc-espressif-esp32s31-drivers-psram`), which maps its own failure into
//! [`BootFailure`](crate::BootFailure).

use oer_protocols_host_link_line::text;
use oer_protocols_host_link_wire::Text;
/// Why the PSRAM did not come up, as its density shows it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PsramFailure {
    /// MR2 holds a density code the boot does not know.
    UnsupportedDensity(u8),
    /// MR2's density differs from the board's PSRAM: the bytes it names, for the
    /// record.
    DensityMismatch { found: u32 },
    /// The points at which the PSRAM reads right are fewer in a row than a start goes on
    /// with: the longest run, if there is any, and how warm the die is, without which a chip
    /// that is only very cold or very hot looks like a bad one.
    ReadWindow {
        found: Option<ReadWindow>,
        sensor: SensorCode,
    },
}

/// The points of the chip's read strobe at which its PSRAM reads right, both ends by
/// their numbers in the chip's walk.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReadWindow {
    pub first: u8,
    pub last: u8,
}

/// What the chip's temperature sensor counted, in the range that its power-on leaves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SensorCode(pub u8);

/// The point that the PSRAM is read at from this start on, the window it is the middle
/// of, and how warm the die was.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReadPointTaken {
    pub window: ReadWindow,
    pub chosen: u8,
    pub sensor: SensorCode,
    /// The measurement's words: before the take, behind it.
    pub words: [u32; 7],
}

impl PsramFailure {
    /// The `reason=` word of the failure line.
    pub fn reason(self) -> Text {
        match self {
            Self::UnsupportedDensity(_) => text!("psram-density-unknown"),
            Self::DensityMismatch { .. } => text!("psram-density-mismatch"),
            Self::ReadWindow { .. } => text!("psram-read-window"),
        }
    }
}

/// The two codes of a supply's level as the boot read them, for its line.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SupplyCodes {
    pub reference: u8,
    pub multiplier: u8,
}

/// Which level the PSRAM is supplied at.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SupplyTaken {
    /// The one computed for every chip: this chip carries no codes.
    Computed,
    /// The one the chip's maker measured.
    Measured(SupplyCodes),
    /// The computed one: the codes the chip carries are no measured level, for one of them
    /// is zero or the voltage they name is none a maker would burn.
    Refused(SupplyCodes),
}

impl SupplyTaken {
    /// The word of the boot's line.
    pub fn name(self) -> Text {
        match self {
            Self::Computed => text!("computed"),
            Self::Measured(_) => text!("measured"),
            Self::Refused(_) => text!("refused"),
        }
    }

    /// The codes read, where the chip carries any.
    pub const fn codes(self) -> Option<SupplyCodes> {
        match self {
            Self::Computed => None,
            Self::Measured(codes) | Self::Refused(codes) => Some(codes),
        }
    }
}
