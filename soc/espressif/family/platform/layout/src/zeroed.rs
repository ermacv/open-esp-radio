//! The input sections the stage-two runtime linker script places in regions
//! the boot zeroes.
//!
//! These output sections are `NOLOAD`: no bytes of their inputs reach the
//! image, and the boot clears the range. A static placed there by name must
//! therefore start as all zero bytes, or its initializer is silently lost; the
//! image linker (`build/image/checks`) refuses a link in which an input there
//! carries one. [`RUNTIME_ZEROED_REGIONS`] is rendered into the build directory
//! (`zeroed-regions.rs`, by this crate's recipe) from the family's
//! `[[sections]]` (`oer_build_chip_facts::sections`), which also gives the
//! chip profiles' `[staged] zeroed-inputs`; a test here keeps it equal to
//! the linker script.

/// One output section the boot zeroes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ZeroedRegion {
    /// The output section in the runtime's script (`runtime.x`).
    pub output: &'static str,
    /// The symbols bounding the zeroed range.
    pub start: &'static str,
    pub end: &'static str,
    /// Who zeroes it.
    pub zeroed_by: &'static str,
    /// The input section patterns the script places there: `name` or
    /// `name.*`.
    pub inputs: &'static [&'static str],
}

include!(concat!(env!("OUT_DIR"), "/zeroed-regions.rs"));

/// Whether an input section named `name` lands in a zeroed region.
pub fn is_zeroed_input(name: &str) -> bool {
    RUNTIME_ZEROED_REGIONS
        .iter()
        .flat_map(|region| region.inputs)
        .any(|pattern| matches_pattern(pattern, name))
}

/// A linker-script input pattern: `name` exactly, or `name.*` for any
/// dotted suffix.
fn matches_pattern(pattern: &str, name: &str) -> bool {
    match pattern.strip_suffix(".*") {
        Some(prefix) => name
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.len() > 1 && rest.starts_with('.')),
        None => name == pattern,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_match_exact_names_and_dotted_suffixes() {
        assert!(is_zeroed_input(".bss.open_radio_pool"));
        assert!(is_zeroed_input(".critical.bss"));
        assert!(is_zeroed_input(".bss.x"));
        assert!(is_zeroed_input("COMMON"));
        assert!(!is_zeroed_input(".psram.noinit.flags"));
        assert!(!is_zeroed_input(".psram.bssx"));
        assert!(!is_zeroed_input(".data.x"));
        assert!(!is_zeroed_input(".rela.dma.bss.x"));
    }
}
