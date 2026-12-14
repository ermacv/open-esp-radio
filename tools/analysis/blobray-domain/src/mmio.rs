//! The difference in memory-mapped behavior between two builds of the same
//! firmware: what each function reads and writes inside the given address
//! windows, compared function by function. Symbol hashes, code layout,
//! branch offsets, the addresses of loaded data and the stored addresses
//! sized symbols contain are not part of it.
use crate::*;
use oer_tools_analysis_function_identity::correspond::Evidence;

/// Where an MMIO access lands.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum MmioLocation {
    /// One exact word.
    At { address: u32 },
    /// An element of a register array the code selects at run time.
    Indexed { progression: IndexedAddress },
}

/// What an MMIO observation records.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MmioOperation {
    Load,
    Store,
    LoadReserved,
    StoreConditional,
    Atomic,
    FloatLoad,
    FloatStore,
}

/// Loaded bits by their use, without sink sites or limit reasons that can
/// change between builds. Used includes both Exact and May dependencies.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MmioReadUses {
    pub used: u32,
    pub preserved: u32,
    pub unknown: u32,
    /// The remainder of the load width after used, unknown and preserved.
    pub unused: u32,
}

impl MmioReadUses {
    pub fn new(reads: &ReadUses, width: oer_tools_analysis_riscv_decode::Width) -> Self {
        let used = reads.uses.iter().fold(0, |bits, usage| bits | usage.bits);
        let unknown = reads
            .unknown
            .iter()
            .fold(0, |bits, limit| bits | limit.bits);
        let preserved = reads.preserved;
        let full = u32::MAX
            .checked_shr(32u32.saturating_sub(u32::from(width.bytes()) * 8))
            .unwrap_or(0);
        Self {
            used,
            preserved,
            unknown,
            unused: full & !(used | preserved | unknown),
        }
    }
}

/// Where a run of stored bits comes from, without what differs between
/// builds of unchanged code.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum MmioStoredSource {
    /// Fixed bits; `value` is the run's bits, right-aligned. A whole word
    /// that lies in a sized symbol the build defines, such as a DMA
    /// descriptor or a handler, names it: the same object moved between
    /// builds stores another value at the same symbol and offset.
    Constant {
        value: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        symbol: Option<MmioSymbolOffset>,
    },
    /// Bits `low..` of a register's value at the function's entry.
    EntryRegister {
        register: u8,
        low: u8,
    },
    /// Bits `low..` of a loaded value: `address` only when it is in a window.
    Load {
        address: Option<u32>,
        width: u8,
        low: u8,
        same_word: bool,
    },
    Unknown,
}

/// An address as a symbol's stable name and the offset into it.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MmioSymbolOffset {
    pub name: String,
    pub offset: u32,
}

/// One run of a stored value's bits.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MmioStoredBits {
    pub low: u8,
    pub width: u8,
    pub source: MmioStoredSource,
}

/// One MMIO access of a function, without what differs between builds of
/// unchanged code: a stored run loaded from outside the windows keeps its
/// width and position but not its data address.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MmioAccess {
    pub location: MmioLocation,
    pub operation: MmioOperation,
    /// Bytes accessed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<RegisterMask>,
    /// For a load: its bit-use classes, independent of instruction shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reads: Option<MmioReadUses>,
    /// For a store: where each run of the stored bits comes from.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stored: Vec<MmioStoredBits>,
}

/// Code of a build that was not analyzed, and why.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MmioGap {
    /// The build's input, by position among its `ROLE=PATH`s.
    pub input: u64,
    /// The object, when the gap is one object of the input.
    pub object: Option<ObjectId>,
    pub reason: String,
}

/// What a build knows of a function.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MmioFunctionState {
    /// Analyzed: its accesses are known.
    Analyzed,
    /// Defined but not analyzed: its accesses are unknown.
    Blocked,
    /// Not defined.
    Absent,
}

/// One function of a build, by its place: the input, the object member and
/// the symbol that define it, and its symbol name as the build spells it.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MmioFunction {
    /// The build's input, by position among its `ROLE=PATH`s.
    pub input: u64,
    /// The archive member, empty for a standalone ELF.
    pub member: String,
    pub symbol: SymbolId,
    /// The symbol name, its invalid UTF-8 replaced; empty for an unnamed
    /// function.
    pub name: String,
}

/// Which functions of the builds one entry is about: a pair, with how the
/// correspondence established it, or a function only one build has.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum MmioCounterparts {
    Pair {
        old: MmioFunction,
        new: MmioFunction,
        evidence: Evidence,
    },
    /// No function of the new build is its counterpart or its candidate.
    Old { function: MmioFunction },
    /// No function of the old build is its counterpart or its candidate.
    New { function: MmioFunction },
}

/// How one function's MMIO behavior differs between the builds. A function
/// one build lacks is all added or all removed; one a build blocks has no
/// accesses compared, only its state.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MmioFunctionChange {
    pub counterparts: MmioCounterparts,
    /// What each build knows of it: old, new.
    pub state: [MmioFunctionState; 2],
    /// Whether each build's analysis of it is complete: an access missing
    /// from an incomplete one may only be unseen. A build that blocks or
    /// lacks the function has no complete analysis of it.
    pub complete: [bool; 2],
    pub removed: Vec<MmioAccess>,
    pub added: Vec<MmioAccess>,
    /// Accesses outside the stack whose address the analysis does not
    /// resolve, in each build: where the comparison sees less.
    pub unresolved: [u64; 2],
}

/// A pair no difference is seen in, although a build blocks it or analyzes
/// it incompletely: an access may be unseen.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MmioUncertainFunction {
    pub old: MmioFunction,
    pub new: MmioFunction,
    pub evidence: Evidence,
    /// What each build knows of it: old, new.
    pub state: [MmioFunctionState; 2],
    /// Whether each build's analysis of it is complete.
    pub complete: [bool; 2],
}

/// The build of a function.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MmioBuild {
    Old,
    New,
}

/// A function the correspondence leaves unpaired although the other build
/// has candidates for it: none of them can be chosen, so its behavior is
/// compared with none.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MmioAmbiguousFunction {
    pub function: MmioFunction,
    pub build: MmioBuild,
    /// What its build knows of it: analyzed or blocked.
    pub state: MmioFunctionState,
    /// Whether its build's analysis of it is complete.
    pub complete: bool,
    pub accesses: Vec<MmioAccess>,
    /// Accesses outside the stack whose address the analysis does not
    /// resolve.
    pub unresolved: u64,
    /// Its candidates in the other build.
    pub candidates: Vec<MmioFunction>,
}

/// The MMIO difference of two builds.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MmioDiff {
    pub ranges: Vec<ImageRegion>,
    /// Functions with MMIO accesses in each build: old, new.
    pub functions: [u64; 2],
    /// Pairs and functions of one build whose accesses differ, whose
    /// unresolved count does, or whose state (analyzed, blocked, absent)
    /// does where that hides or changes MMIO behavior, in the order of their
    /// demangled names.
    pub changes: Vec<MmioFunctionChange>,
    /// Pairs that `changes` does not list but whose sameness is not shown:
    /// blocked or incompletely analyzed in a build, in the order of their
    /// demangled names.
    pub uncertain: Vec<MmioUncertainFunction>,
    /// Functions left unpaired with candidates where the function or a
    /// candidate has MMIO accesses or is blocked, in the order of their
    /// demangled names.
    pub ambiguous: Vec<MmioAmbiguousFunction>,
    /// Functions each build blocks, old and new: their accesses are unknown.
    pub blocked: [u64; 2],
    /// Why code of each build was not analyzed, old and new: code no
    /// function is selected or analyzed from, or facts a build lacks.
    pub gaps: [Vec<MmioGap>; 2],
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_comparison_keeps_classes_but_ignores_sink_sites_and_limit_reasons() {
        let mut reads = ReadUses {
            uses: vec![
                ReadUse {
                    bits: 1,
                    sink: ReadSink::Return { register: 10 },
                    precision: ReadPrecision::Exact,
                },
                ReadUse {
                    bits: 3,
                    sink: ReadSink::Branch { site: 12 },
                    precision: ReadPrecision::May,
                },
            ],
            unknown: vec![ReadLimit {
                bits: 4,
                limit: ReadLimitKind::StackSpill,
            }],
            preserved: 8,
            unused: 0xf0,
        };
        let projected = MmioReadUses::new(&reads, oer_tools_analysis_riscv_decode::Width::Byte);
        assert_eq!(
            projected,
            MmioReadUses {
                used: 3,
                unknown: 4,
                preserved: 8,
                unused: 0xf0
            }
        );
        reads.uses[0].sink = ReadSink::Return { register: 11 };
        reads.uses[1].sink = ReadSink::Branch { site: 24 };
        reads.unknown[0].limit = ReadLimitKind::WorkLimit;
        assert_eq!(
            MmioReadUses::new(&reads, oer_tools_analysis_riscv_decode::Width::Byte),
            projected
        );
        reads.uses[0].precision = ReadPrecision::May;
        assert_eq!(
            MmioReadUses::new(&reads, oer_tools_analysis_riscv_decode::Width::Byte),
            projected
        );
        assert_eq!(
            MmioReadUses::new(&reads, oer_tools_analysis_riscv_decode::Width::Half).unused,
            0xfff0
        );
        reads.uses[1].bits = 0x13;
        assert_ne!(
            MmioReadUses::new(&reads, oer_tools_analysis_riscv_decode::Width::Byte),
            projected
        );
    }
}
