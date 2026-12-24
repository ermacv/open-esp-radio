//! The PSRAM's failure, as the boot reports it. The bring-up, the mapping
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
