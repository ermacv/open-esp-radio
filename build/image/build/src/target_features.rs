//! The harts' extensions an image is compiled for, derived from the chip
//! facts: every standard name the harts' `isa` holds beyond the Rust
//! target's letters, as `-C target-feature`. The vendor's extensions
//! (`vendor-extensions`) are no names of the standard and stay out; no
//! name of the standard is left out. Beside them stands what the harts do with a misaligned
//! access (`misaligned-access`). The same option asks for the
//! linker's relaxation (`relax`), which is no extension of the harts.

use oer_build_chip_facts::MisalignedAccess;
use oer_portable_machine_isa::{Isa, Name};
use oer_portable_values_bounded::Set;

use crate::Result;

/// The compiler's feature that writes the relocations the linker relaxes
/// (`R_RISCV_RELAX` on each call and address, `R_RISCV_ALIGN` at each
/// alignment of code): a call within reach becomes `jal` or `c.jal`.
pub const RELAX: &str = "relax";

/// The compiler's feature by which it holds a load and a store of a half or a word off its
/// alignment for fast, and makes them; without it, it takes such a value by octets.
pub const MISALIGNED: &str = "unaligned-scalar-mem";

/// What the harts have beyond the Rust target.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TargetFeatures {
    names: Set<Name>,
    misaligned: MisalignedAccess,
}

impl TargetFeatures {
    /// Nothing beyond the target.
    pub const NONE: Self = Self {
        names: Set::EMPTY,
        misaligned: MisalignedAccess::Avoided,
    };

    /// The names `isa` holds that the bare-metal RV32 `rust_target`
    /// (`riscv32<letters>-unknown-none-elf`) does not, of harts whose misaligned accesses are
    /// `misaligned`.
    pub fn of(isa: &str, misaligned: MisalignedAccess, rust_target: &str) -> Result<Self> {
        let harts =
            Isa::parse(isa).map_err(|error| format!("the harts' ISA `{isa}`: {error:?}"))?;
        let letters = rust_target
            .strip_prefix("riscv32")
            .and_then(|rest| rest.strip_suffix("-unknown-none-elf"))
            .ok_or_else(|| format!("`{rust_target}` is no bare-metal RV32 target"))?;
        let target = format!("rv32{letters}");
        let target = Isa::parse(&target)
            .map_err(|error| format!("the letters of `{rust_target}`: {error:?}"))?;
        if !harts.held().includes(target.held()) {
            return Err(format!("`{rust_target}` holds names ISA `{isa}` does not").into());
        }
        Ok(Self {
            names: harts.held().without(target.held()),
            misaligned,
        })
    }

    /// The codegen option enabling the names, in the order of
    /// [`oer_portable_machine_isa::Name`], then [`MISALIGNED`] where the harts are fast at it,
    /// and then [`RELAX`].
    pub fn option(self) -> String {
        let names: Vec<String> = self
            .names
            .members()
            .map(|name| format!("+{}", name.text()))
            .chain(match self.misaligned {
                MisalignedAccess::Fast => Some(format!("+{MISALIGNED}")),
                MisalignedAccess::Avoided => None,
            })
            .chain([format!("+{RELAX}")])
            .collect();
        format!("target-feature={}", names.join(","))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_s31_set_is_every_name_beyond_imafc_zcmt_included() {
        let features = TargetFeatures::of(
            "rv32imafc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp_zcmt",
            MisalignedAccess::Fast,
            "riscv32imafc-unknown-none-elf",
        )
        .unwrap();
        assert_eq!(
            features.option(),
            "target-feature=+zifencei,+zcb,+zcmp,+zcmt,+zba,+zbb,+zbs,+unaligned-scalar-mem,+relax"
        );
    }

    #[test]
    fn a_target_with_every_name_of_the_harts_adds_relax_alone() {
        let features = TargetFeatures::of(
            "rv32imac",
            MisalignedAccess::Avoided,
            "riscv32imac-unknown-none-elf",
        )
        .unwrap();
        assert_eq!(features, TargetFeatures::NONE);
        assert_eq!(features.option(), "target-feature=+relax");
    }

    #[test]
    fn a_target_beyond_the_harts_or_no_rv32_target_is_refused() {
        assert!(
            TargetFeatures::of(
                "rv32imac",
                MisalignedAccess::Avoided,
                "riscv32imafc-unknown-none-elf"
            )
            .is_err()
        );
        assert!(
            TargetFeatures::of(
                "rv32imac",
                MisalignedAccess::Avoided,
                "riscv64imac-unknown-none-elf"
            )
            .is_err()
        );
        assert!(
            TargetFeatures::of("rv32imac", MisalignedAccess::Avoided, "thumbv7em-none-eabi")
                .is_err()
        );
        assert!(
            TargetFeatures::of(
                "x86",
                MisalignedAccess::Avoided,
                "riscv32imac-unknown-none-elf"
            )
            .is_err()
        );
    }
}
