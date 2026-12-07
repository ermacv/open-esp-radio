//! Static RV32 image values: the ELF ABI, load segments and executable
//! mappings. No loading or relocation.
use serde::{Deserialize, Serialize};

/// ELF-declared floating-point calling convention, separate from instruction
/// coverage and from the integer analysis profile. No execution support implied.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RiscvAbi {
    Ilp32,
    Ilp32f,
    Ilp32d,
}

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
    pub fn cover(windows: &[ReadOnlyWindow], start: u64, length: u64) -> bool {
        let Some(end) = start.checked_add(length) else {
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
        match self {
            Self::Word { address, .. } => (u64::from(address), u64::from(address) + 4),
            Self::Bytes { start, length } => {
                (u64::from(start), u64::from(start) + u64::from(length))
            }
        }
    }

    /// Whether it covers all of `[start, start + length)`.
    pub fn covers(self, start: u64, length: u64) -> bool {
        let (first, end) = self.range();
        start >= first && start.saturating_add(length) <= end
    }

    /// Whether it covers any byte of `[start, start + length)`.
    pub fn touches(self, start: u64, length: u64) -> bool {
        let (first, end) = self.range();
        start < end && start.saturating_add(length) > first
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
