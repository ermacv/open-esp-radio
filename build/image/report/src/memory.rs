//! The memory of an image: its sections by region and kind, the totals, the
//! stacks' allocations and bounds, the frames and the type inventory, as
//! the image checks measure them.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Aggregate and array layouts smaller than this are omitted from the inventory.
pub const TYPE_MIN_BYTES: u64 = 256;

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Measurements {
    pub sections: BTreeMap<String, Section>,
    /// Raw executable, read-only and filler bytes, and owned RAM, by memory kind.
    /// Embedded payload deduplication is recorded by the bundle summary.
    pub totals: BTreeMap<Memory, Totals>,
    pub allocated_stacks: BTreeMap<String, u64>,
    pub bounds: BTreeMap<String, StackBound>,
    /// All aliases of every compiler frame record. Multiple implementations
    /// of the same demangled name retain their individual sizes, sorted.
    pub frames: BTreeMap<String, Vec<u64>>,
    pub types: BTreeMap<String, u64>,
    pub resources: Resources,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Section {
    pub memory: Memory,
    pub class: SectionClass,
    pub filler: Vec<Filler>,
    pub nobits: bool,
    pub executable: bool,
    pub writable: bool,
    pub address: u64,
    pub bytes: u64,
}

/// The memory a section lies in, by its region's attributes: internal RAM
/// (the application's SRAM and the retained memory) is uncached, PSRAM cached
/// and writable, flash cached and read-only. The variants stand in their
/// names' order, so a map keyed by them writes its keys as before.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Memory {
    Flash,
    Psram,
    Sram,
}

/// An input-free range defined by a canonical linker alignment contract.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Filler {
    pub address: u64,
    pub bytes: u64,
    pub contract: String,
}

/// Contents and storage are independent: executable/read-only SRAM is also RAM.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SectionClass {
    Code,
    Writable,
    ReadOnly,
    Filler,
}

impl Section {
    pub fn is_ram(&self) -> bool {
        self.class != SectionClass::Filler
            && (self.memory == Memory::Sram || (self.memory == Memory::Psram && self.writable))
    }

    /// SRAM only: the memory whose growth stops a pull request.
    pub fn is_sram(&self) -> bool {
        self.class != SectionClass::Filler && self.memory == Memory::Sram
    }

    pub fn image_content_bytes(&self) -> u64 {
        if self.is_image_content() {
            // A section's filler lies inside it: never more than its bytes.
            self.bytes.saturating_sub(
                self.filler
                    .iter()
                    .fold(0, |total: u64, range| total.saturating_add(range.bytes)),
            )
        } else {
            0
        }
    }

    pub fn is_image_content(&self) -> bool {
        !self.nobits && matches!(self.class, SectionClass::Code | SectionClass::ReadOnly)
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Totals {
    pub code: u64,
    pub read_only: u64,
    pub filler: u64,
    pub ram: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Resources {
    pub work_units: u64,
    pub work_limit: u64,
    /// Function facts with an incomplete local CFG, including companions.
    /// Operation resource exhaustion returns an error, never a partial result.
    pub partial_functions: usize,
    pub partial_bounds: usize,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StackBound {
    pub root: String,
    pub bytes: u64,
    pub complete: bool,
    /// Offsets retain separate machine sites; comparison uses source identity
    /// and multiplicity rather than these layout-dependent offsets.
    pub holes: BTreeSet<Hole>,
    pub assumptions: BTreeSet<String>,
    pub maximum_frame: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Hole {
    pub function: String,
    /// Its offset in its function; none for a hole of the whole image.
    pub offset: Option<u32>,
    pub inline_chain: Vec<String>,
    pub reason: String,
}

#[cfg(test)]
mod memory_tests {
    use super::*;

    #[test]
    fn a_memory_is_written_by_its_name_and_a_map_of_them_keeps_the_names_order() {
        assert_eq!(
            serde_json::to_string(&[Memory::Sram, Memory::Psram, Memory::Flash]).unwrap(),
            r#"["sram","psram","flash"]"#
        );
        let totals: BTreeMap<Memory, u8> =
            [(Memory::Sram, 1), (Memory::Psram, 2), (Memory::Flash, 3)].into();
        assert_eq!(
            serde_json::to_string(&totals).unwrap(),
            r#"{"flash":3,"psram":2,"sram":1}"#
        );
        assert_eq!(
            serde_json::from_str::<BTreeMap<Memory, u8>>(r#"{"sram":1,"flash":3}"#).unwrap(),
            [(Memory::Sram, 1), (Memory::Flash, 3)].into()
        );
        // A name no memory has is refused, as before no reader could tell.
        assert!(serde_json::from_str::<Memory>(r#""dram""#).is_err());
    }
}
