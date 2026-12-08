//! The harts' extensions an image is compiled for, derived from the chip
//! facts: every standard name the harts' `isa` holds beyond the Rust
//! target's letters, as `-C target-feature`. The vendor's extensions
//! (`vendor-extensions`) are no names of the standard and stay out; no
//! name of the standard is left out. The same option asks for the
//! linker's relaxation (`relax`), which is no extension of the harts.

use oer_portable_riscv_isa::{Isa, Names};

use crate::Result;

/// The compiler's feature that writes the relocations the linker relaxes
/// (`R_RISCV_RELAX` on each call and address, `R_RISCV_ALIGN` at each
/// alignment of code): a call within reach becomes `jal` or `c.jal`.
pub const RELAX: &str = "relax";

/// What code built for the bare-metal RV32 `rust_target` may hold, by the
/// letters of its name (`riscv32imafc` holds `rv32imafc`), as the decoder
/// decodes them: the set of the toolchain's prebuilt archives.
pub fn target_set(rust_target: &str) -> Result<oer_tools_analysis_riscv_decode::Extensions> {
    let letters = rust_target
        .strip_prefix("riscv32")
        .and_then(|rest| rest.strip_suffix("-unknown-none-elf"))
        .ok_or_else(|| format!("`{rust_target}` is no bare-metal RV32 target"))?;
    let isa = format!("rv32{letters}");
    match oer_tools_analysis_riscv_decode::FileSet::read(Some(&isa))
        .map_err(|error| format!("the letters of `{rust_target}`: {error:?}"))?
    {
        oer_tools_analysis_riscv_decode::FileSet::Declared(declared) => Ok(declared.set),
        oer_tools_analysis_riscv_decode::FileSet::Undeclared => {
            Err(format!("`{rust_target}` declares no set").into())
        }
    }
}

/// The names the harts hold beyond the Rust target.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TargetFeatures(Names);

impl TargetFeatures {
    /// No name beyond the target: the target's own set.
    pub const NONE: Self = Self(Names::NONE);

    /// The names `isa` holds that the bare-metal RV32 `rust_target`
    /// (`riscv32<letters>-unknown-none-elf`) does not.
    pub fn of(isa: &str, rust_target: &str) -> Result<Self> {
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
        Ok(Self(
            harts
                .held()
                .iter()
                .filter(|name| !target.holds(*name))
                .fold(Names::NONE, Names::with),
        ))
    }

    /// The codegen option enabling the names, in the order of
    /// [`oer_portable_riscv_isa::Name`], and then [`RELAX`].
    pub fn option(self) -> String {
        let names: Vec<String> = self
            .0
            .iter()
            .map(|name| format!("+{}", name.text()))
            .chain([format!("+{RELAX}")])
            .collect();
        format!("target-feature={}", names.join(","))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_targets_set_is_its_letters_alone() {
        use oer_tools_analysis_riscv_decode::Extensions;
        let set = target_set("riscv32imafc-unknown-none-elf").unwrap();
        for held in [Extensions::M, Extensions::A, Extensions::F, Extensions::C] {
            assert!(set.contains(held));
        }
        for beyond in [Extensions::ZCB, Extensions::ZCMP, Extensions::ZBA] {
            assert!(!set.contains(beyond));
        }
        assert!(
            target_set("riscv32imac-unknown-none-elf")
                .unwrap()
                .contains(Extensions::C)
        );
        assert!(
            !target_set("riscv32imac-unknown-none-elf")
                .unwrap()
                .contains(Extensions::F)
        );
        assert!(target_set("thumbv7em-none-eabi").is_err());
    }

    #[test]
    fn the_s31_set_is_every_name_beyond_imafc_zcmt_included() {
        let features = TargetFeatures::of(
            "rv32imafc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp_zcmt",
            "riscv32imafc-unknown-none-elf",
        )
        .unwrap();
        assert_eq!(
            features.option(),
            "target-feature=+zifencei,+zcb,+zcmp,+zcmt,+zba,+zbb,+zbs,+relax"
        );
    }

    #[test]
    fn a_target_with_every_name_of_the_harts_adds_relax_alone() {
        let features = TargetFeatures::of("rv32imac", "riscv32imac-unknown-none-elf").unwrap();
        assert_eq!(features, TargetFeatures::NONE);
        assert_eq!(features.option(), "target-feature=+relax");
    }

    #[test]
    fn a_target_beyond_the_harts_or_no_rv32_target_is_refused() {
        assert!(TargetFeatures::of("rv32imac", "riscv32imafc-unknown-none-elf").is_err());
        assert!(TargetFeatures::of("rv32imac", "riscv64imac-unknown-none-elf").is_err());
        assert!(TargetFeatures::of("rv32imac", "thumbv7em-none-eabi").is_err());
        assert!(TargetFeatures::of("x86", "riscv32imac-unknown-none-elf").is_err());
    }
}
