//! Static RV32 image values: load segments and executable mappings. No
//! loading or relocation.
use oer_portable_values_address_space::Offset;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageSegment {
    pub address: u64,
    pub file_offset: u64,
    pub file_size: u64,
    pub memory_size: u64,
    pub flags: u32,
}

/// An address range the caller asserts is read-only at run time whatever the
/// image's section flags say, such as flash mapped for reading: an analysis
/// reads constants from the file-backed bytes inside it. The caller takes it
/// from the chip's memory map; nothing infers it from the image.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadOnlyWindow {
    pub start: u32,
    pub length: u64,
}

impl ReadOnlyWindow {
    /// Whether one of `windows` holds all of `[start, start + length)`.
    pub fn cover(windows: &[ReadOnlyWindow], start: u64, length: Offset) -> bool {
        let Some(end) = start.checked_add(u64::from(length.get())) else {
            return false;
        };
        windows.iter().any(|window| {
            let first = u64::from(window.start);
            start >= first
                && first
                    .checked_add(window.length)
                    .is_some_and(|last| end <= last)
        })
    }
}

/// What a caller declares constant beyond what the image proves: the
/// caller's claim, which an analysis checks only against the stores it sees.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Declared {
    /// One aligned word that holds `value` at every load, whatever the file
    /// holds there (a word placed in RAM has no bytes of its own).
    Word { address: u32, value: u32 },
    /// A range of a writable section whose file bytes are constant.
    Bytes { start: u32, length: u32 },
}

impl Declared {
    /// The bytes it covers: `[start, end)`.
    pub fn range(self) -> (u64, u64) {
        let start = match self {
            Self::Word { address, .. } => address,
            Self::Bytes { start, .. } => start,
        };
        (
            u64::from(start),
            u64::from(start) + u64::from(self.length().get()),
        )
    }

    /// The extent it covers.
    pub fn length(self) -> Offset {
        match self {
            Self::Word { .. } => Offset::WORD,
            Self::Bytes { length, .. } => Offset::new(length),
        }
    }

    /// Whether it covers all of `[start, start + length)`.
    pub fn covers(self, start: u64, length: Offset) -> bool {
        let (first, end) = self.range();
        start >= first && start.saturating_add(u64::from(length.get())) <= end
    }

    /// Whether it covers any byte of `[start, start + length)`.
    pub fn touches(self, start: u64, length: Offset) -> bool {
        let (first, end) = self.range();
        start < end && start.saturating_add(u64::from(length.get())) > first
    }
}

/// A declaration's place in the caller's list of declarations, as a
/// function's records name the declaration a load read.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct DeclarationIndex(u32);

impl DeclarationIndex {
    /// The declaration a record names.
    pub const fn new(index: u32) -> Self {
        Self(index)
    }

    /// The declaration at `position` of the caller's list; none where a
    /// record could not name it.
    pub fn of_position(position: usize) -> Option<Self> {
        u32::try_from(position).ok().map(Self)
    }

    /// The index as a record writes it.
    pub const fn get(self) -> u32 {
        self.0
    }
}

impl std::fmt::Display for DeclarationIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}

/// A declaration with the caller's text for where it comes from.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Declaration {
    pub declared: Declared,
    pub source: String,
}

/// What an image's memory holds constant: the sections the image proves,
/// the caller's read-only windows over whole sections, and the caller's
/// declarations (a word or a range), each read before the file's bytes.
#[derive(Clone, Copy, Debug, Default)]
pub struct ConstantMemory<'a> {
    pub read_only: &'a [ReadOnlyWindow],
    pub declarations: &'a [Declaration],
}
