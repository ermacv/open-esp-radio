//! Why each HP core last left reset, from the LP always-on reset-cause
//! words.
//!
//! Each HP core has its own read-only cause word in `LP_AON_CLKRST`; its
//! six-bit cause field keeps the code until the next reset. The codes are the
//! field's dictionary in the register model ([`HpcoreResetCause`]).
//!
//! SOURCE: rev0 ROM `esp32s31_rev0_rom.elf` (pin `esp32s31/rom`),
//! `rom[]::rtc_get_reset_reason` at 0x2f805938, read with `cargo blobray
//! function-records` and `register-accesses`: the function takes the core
//! number, loads `HPCORE0_RESET_CAUSE` for core 0 and `HPCORE1_RESET_CAUSE`
//! for any other value, and returns the cause field (`srli 1`, `andi 63`); no
//! other bit reaches the result.

use oer_portable_machine_mmio::{At, Placement};
use oer_portable_values_bounded::bits::U32;
pub use oer_soc_espressif_esp32s31_pac::lp_aonclkrst::hpcore_reset_cause::HpcoreResetCause;

use oer_soc_espressif_esp32s31_pac::{
    instances, lp_aonclkrst::LpAonResetCause, ownership::ResetCausePeripherals,
};

use crate::system::platform::{HARTS, Hart};

#[cfg(test)]
mod tests;

/// A reset-cause code, as the cause field holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetCause {
    /// A code the field's dictionary names.
    Named(HpcoreResetCause),
    /// A code the dictionary does not name, as read.
    Other(U32<6>),
}

impl ResetCause {
    /// The cause the field's `code` names.
    pub const fn of_code(code: U32<6>) -> Self {
        match HpcoreResetCause::from_bits(code) {
            Some(named) => Self::Named(named),
            None => Self::Other(code),
        }
    }

    /// The field's code of this cause.
    pub const fn code(self) -> U32<6> {
        match self {
            Self::Named(named) => named.bits(),
            Self::Other(code) => code,
        }
    }
}

/// The reset-cause words of both HP cores.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct ResetCauseRegisters<P: Placement = At<instances::LpAonClkrst>>(LpAonResetCause<P>);

impl ResetCauseRegisters {
    /// Own the root's reset-cause partition.
    pub(crate) fn new(peripherals: ResetCausePeripherals) -> Self {
        Self(peripherals.lp_aon_reset_cause)
    }
}

/// The reset cause of each HP core, read once after boot: the words hold
/// until the next reset.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ResetCauses {
    causes: [ResetCause; HARTS],
}

impl ResetCauses {
    /// Read both cores' causes; the owner is not needed again.
    pub fn read<P: Placement>(registers: ResetCauseRegisters<P>) -> Self {
        Self::held(&registers.0)
    }

    /// Both cores' causes as `words` hold them.
    pub(crate) fn held<P: Placement>(words: &LpAonResetCause<P>) -> Self {
        Self {
            causes: Hart::ALL.map(|hart| {
                ResetCause::of_code(
                    words
                        .read_hpcore_reset_cause(hart.index())
                        .hpcore_reset_cause(),
                )
            }),
        }
    }

    /// Why `hart` last left reset.
    pub const fn of(self, hart: Hart) -> ResetCause {
        *hart.at(&self.causes)
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<'a> ResetCauseRegisters<oer_portable_machine_mmio::Host<'a>> {
    /// The reset-cause words over host memory from the instance's base.
    pub fn host(words: &'a mut [u32]) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {
        LpAonResetCause::host(words).map(Self)
    }
}
