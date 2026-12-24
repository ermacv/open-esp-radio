//! The PSRAM's failure and its supply, as the boot reports them. The bring-up, the mapping
//! and the loan are each chip's driver's (on the S31,
//! `oer-soc-espressif-esp32s31-drivers-psram`), which maps its own failure into
//! [`BootFailure`](crate::BootFailure).

/// Why the PSRAM did not come up, as its density shows it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PsramFailure {
    /// MR2 holds a density code the boot does not know.
    UnsupportedDensity(u8),
    /// MR2's density differs from the board's PSRAM: the bytes it names, for the
    /// record.
    DensityMismatch { found: u32 },
}

impl PsramFailure {
    /// The `reason=` word of the failure line.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::UnsupportedDensity(_) => "psram-density-unknown",
            Self::DensityMismatch { .. } => "psram-density-mismatch",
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
    pub const fn name(self) -> &'static str {
        match self {
            Self::Computed => "computed",
            Self::Measured(_) => "measured",
            Self::Refused(_) => "refused",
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
