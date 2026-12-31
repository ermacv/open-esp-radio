//! Register-access observations are separate from physical hardware declarations.
use crate::*;
use oer_portable_values_address_space::{Address, Image};

/// For a load or selected call-result word: what happens to each bit of the loaded value inside the function.
/// Every bit of the access or result-word width is in exactly one class:
/// used > unknown > preserved > unused.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadUses {
    /// Bits that reach at least one sink.
    pub uses: Vec<ReadUse>,
    /// Bits not followed to the end, with the reason.
    pub unknown: Vec<ReadLimit>,
    /// Only back into the same word at the same position (RMW keeps them).
    pub preserved: u32,
    /// Proven to reach no sink.
    pub unused: u32,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadUse {
    pub bits: u32,
    pub sink: ReadSink,
    pub precision: ReadPrecision,
}

#[derive(Clone, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ReadSink {
    /// Condition operand.
    Branch { site: u64 },
    /// Jump-table index.
    Dispatch { site: u64 },
    /// Indirect call or jump target.
    IndirectTarget { site: u64 },
    /// Address of another memory access.
    Address { site: u64 },
    /// Value at return.
    Return { register: u8 },
    /// Another word, or the same word at another position / after a
    /// non-identity transformation.
    Store {
        site: u64,
        address: Option<u32>,
        same_word: bool,
    },
    CallArgument {
        site: u64,
        register: u8,
        callee: Option<CallTarget>,
        /// Pure, uninverted wiring: source bit i arrives at argument bit i + shift.
        /// Caller wiring is independent of May consumption inside the callee.
        /// Omitted when unknown or when call-result tracking was not requested.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shift: Option<i8>,
    },
}

// Inventory reasons include Debug text. Optional query metadata must not alter
// the load-only report's diagnostics merely by adding an absent field.
impl std::fmt::Debug for ReadSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Branch { site } => f.debug_struct("Branch").field("site", site).finish(),
            Self::Dispatch { site } => f.debug_struct("Dispatch").field("site", site).finish(),
            Self::IndirectTarget { site } => f
                .debug_struct("IndirectTarget")
                .field("site", site)
                .finish(),
            Self::Address { site } => f.debug_struct("Address").field("site", site).finish(),
            Self::Return { register } => f
                .debug_struct("Return")
                .field("register", register)
                .finish(),
            Self::Store {
                site,
                address,
                same_word,
            } => f
                .debug_struct("Store")
                .field("site", site)
                .field("address", address)
                .field("same_word", same_word)
                .finish(),
            Self::CallArgument {
                site,
                register,
                callee,
                shift,
            } => {
                let mut out = f.debug_struct("CallArgument");
                out.field("site", site)
                    .field("register", register)
                    .field("callee", callee);
                if let Some(shift) = shift {
                    out.field("shift", &Some(shift));
                }
                out.finish()
            }
        }
    }
}

/// The callee of a call or tail call, as far as the analysis resolves it.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallTarget {
    /// The target address when the transfer resolves to one (an executable
    /// input's included).
    pub address: Option<u32>,
    /// The defining function among the analyzed inputs, when it is one.
    pub function: Option<LibraryFunction>,
    /// The symbol at the target (an analyzed input's or an executable
    /// input's), when one names it.
    pub name: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReadPrecision {
    /// Bit-for-bit flow: moves, and/or/xor with constants, shifts by a constant.
    Exact,
    /// Through arithmetic or comparison.
    May,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadLimit {
    pub bits: u32,
    pub limit: ReadLimitKind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReadLimitKind {
    PartialFunction,
    StackSpill,
    UnsupportedOperation,
    WorkLimit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RegisterMaskKind {
    /// Stored bits not copied identically from the same word, in a write
    /// that preserves at least one bit of that word at its original position.
    /// This is an expression observation, not a claim of hardware RMW safety.
    WriteReplacement,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterMask {
    pub kind: RegisterMaskKind,
    pub bits: u32,
}
/// One run of bits of a stored value with a common source.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredBits {
    /// The run's lowest bit in the stored value.
    pub low: u8,
    pub width: u8,
    pub source: StoredBitsSource,
}

/// Where a run of stored bits comes from. These are expression observations
/// of one store, not a claim that the path reaching it runs.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum StoredBitsSource {
    /// Fixed bits; `value` is the run's bits, right-aligned.
    Constant { value: u32 },
    /// Bits `low..` of a register's value at the function's entry: an
    /// argument for `a0`..`a7`.
    EntryRegister { register: u8, low: u8 },
    /// Bits `low..` of a value the function loaded; `address` when it is one
    /// exact address, and `same_word` when that is the stored word itself
    /// (bits a read-modify-write keeps).
    Load {
        address: Option<u32>,
        width: u8,
        low: u8,
        same_word: bool,
    },
    /// No exact source.
    Unknown,
}

/// An address the analysis computes as `base + stride * index` from one
/// unknown index, every step exact modulo 2^32: an array element the code
/// selects at run time. Each address of the progression is a may-address; no
/// index value is claimed to occur.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexedAddress {
    /// The address at index zero.
    pub base: u32,
    /// The distance between consecutive indices; never zero.
    pub stride: i32,
    /// The index lies in `0..count` when its expression proves that bound
    /// (a mask, a zero-extending load, an unsigned remainder or right
    /// shift); `None` when any 32-bit index is possible.
    pub count: Option<u32>,
    /// The function's parameter `a<parameter>` that the index is, unchanged
    /// since the function's entry: its callers give it its values. `None`
    /// where the index is anything else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameter: Option<u8>,
}

impl IndexedAddress {
    /// The address at `index`: the machine's value of the progression,
    /// an address where it is accessed.
    pub fn at(&self, index: u32) -> Address<Image> {
        Address::new(
            self.base
                .wrapping_add((self.stride as u32).wrapping_mul(index)),
        )
    }

    /// Whether some index inside the proven bound reaches the 32-bit word
    /// at `word`: one of its four bytes is the address at that index. An
    /// unbounded index wraps modulo 2^32, so it reaches every word its
    /// stride's power of two allows: a selection never hides a may-access.
    pub fn may_reach_word(&self, word: Address<Image>) -> bool {
        let word = word.get() & !3;
        (0..4).any(|byte| {
            self.index_of(Address::new(word.wrapping_add(byte)))
                .is_some()
        })
    }

    /// The smallest index whose address is `address`, inside the bound.
    pub fn index_of(&self, address: Address<Image>) -> Option<u32> {
        let stride = self.stride as u32;
        let distance = address.get().wrapping_sub(self.base);
        // `stride * index == distance (mod 2^32)`: with `stride = 2^k * odd`,
        // a solution exists only when `2^k` divides the distance, and then
        // the smallest one is `(distance / 2^k) * odd^-1` modulo `2^(32-k)`.
        let shift = stride.trailing_zeros();
        if shift >= 32 || distance.trailing_zeros() < shift {
            return None;
        }
        let odd = stride >> shift;
        let modulus_mask = u32::MAX >> shift;
        let index = (distance >> shift).wrapping_mul(inverse(odd)) & modulus_mask;
        match self.count {
            Some(count) if index >= count => None,
            _ => Some(index),
        }
    }
}

/// The multiplicative inverse of an odd `value` modulo 2^32.
fn inverse(value: u32) -> u32 {
    // Newton's iteration doubles the correct low bits each step from the
    // three an odd number is its own inverse in.
    let mut inverse = value;
    for _ in 0..4 {
        inverse = inverse.wrapping_mul(2u32.wrapping_sub(value.wrapping_mul(inverse)));
    }
    inverse
}

/// A function one captured library input defines.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryFunction {
    /// Position of the defining input among the analyzed inputs.
    pub input: u64,
    pub symbol: SymbolId,
    #[serde(with = "oer_analysis_riscv_model::symbol_name::option")]
    pub name: Option<Vec<u8>>,
}

/// Why one function cannot be analyzed: a fact of the function, or of the
/// section or object it lies in. Never a fault of the request, the input's
/// bytes or the tool, which end the operation with their own error.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FunctionBlock {
    /// Its symbol has no size, so the function has no extent.
    UnknownExtent,
    /// Its extent starts at an odd address or leaves its section.
    ExtentOutsideSection,
    /// Its section holds no file bytes (`SHT_NOBITS`).
    NoFileBytes,
    /// Its section's relocations are outside the static profile.
    Relocations(RelocationProfile),
    /// A mapping symbol of its section names an ISA beyond RV32.
    MappingIsa,
    /// The object it lies in is outside the profile.
    Object(OutsideProfile),
}
impl std::fmt::Display for FunctionBlock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownExtent => f.write_str("its symbol size is unknown, so it has no extent"),
            Self::ExtentOutsideSection => {
                f.write_str("its extent is misaligned or leaves its section")
            }
            Self::NoFileBytes => f.write_str("its section has no file-backed bytes"),
            Self::Relocations(profile) => write!(f, "its section's relocations: {profile}"),
            Self::MappingIsa => {
                f.write_str("a mapping symbol of its section names an ISA beyond RV32")
            }
            Self::Object(profile) => write!(f, "its object: {profile}"),
        }
    }
}

/// Relocations of a code section the static profile does not read.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RelocationProfile {
    /// They name a symbol table other than the static one.
    NonStaticSymbolTable,
    /// The section has several relocation sections.
    SeveralRelocationSections,
    /// One targets something other than a symbol.
    NonSymbolTarget,
}
impl std::fmt::Display for RelocationProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NonStaticSymbolTable => {
                "relocations using a non-static symbol table require a dynamic relocation profile"
            }
            Self::SeveralRelocationSections => "multiple relocation sections for code section",
            Self::NonSymbolTarget => "non-symbol ELF relocation target",
        })
    }
}

/// One argument register's value at a call site.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ArgumentValue {
    Constant {
        value: u32,
    },
    ImageAddress {
        address: u32,
    },
    Symbol {
        #[serde(with = "oer_analysis_riscv_model::symbol_name")]
        name: Vec<u8>,
        addend: i64,
    },
    Section {
        section: u32,
        offset: i64,
    },
    EntryStack {
        offset: i64,
    },
    /// One of a finite set; no element is selected by the analysis.
    Alternatives {
        values: Vec<ArgumentValue>,
    },
    /// The calling function's own argument `a<index>` at its entry.
    EntryArgument {
        index: u8,
    },
    /// Another register's value at the calling function's entry.
    EntryRegister {
        register: u8,
    },
    /// No leaf of the above: `cause` says what the analysis holds instead.
    Unknown {
        cause: UnknownCause,
    },
}

/// What stands in an argument register that is no [`ArgumentValue`] leaf.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum UnknownCause {
    /// The analysis holds no value for the register: a gap before the site
    /// (an opaque call outside the ABI's preserved registers, an instruction
    /// without semantics), or a join of values it does not keep apart.
    NoValue,
    /// A word loaded from memory the analysis does not read as constant.
    Load,
    /// A result of the call at `callsite` (the transfer's offset).
    CallResult { callsite: u64 },
    /// An arithmetic combination the analysis does not reduce to a leaf.
    Arithmetic,
}

/// One outcome of analyzing every function of captured libraries for the
/// memory addresses they access, in input, object and symbol order.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum RegisterAccess {
    /// One selected call's result word, tracked by the same flow as loads.
    CallResult {
        function: LibraryFunction,
        site: u64,
        callee: Box<CallTarget>,
        /// Physical RV32 result register (x10, or x11 for a u64 contract).
        register: u8,
        /// a0..a7 before this transfer, in the call-arguments vocabulary.
        arguments: Vec<ArgumentValue>,
        reads: ReadUses,
    },
    /// One candidate address an analyzed function's record accesses.
    Observation {
        function: LibraryFunction,
        record: u64,
        fact: Box<FunctionRecord>,
        /// None retains an unresolved or nonnumeric address; never silently absent.
        address: Option<u32>,
        alternative: Option<u8>,
        /// For an unresolved address computed from one unknown index: the
        /// array progression it selects from.
        #[serde(skip_serializing_if = "Option::is_none")]
        indexed: Option<IndexedAddress>,
        mask: Option<RegisterMask>,
        /// For a store: where each run of the stored bits comes from, low run
        /// first, covering the access width. Absent for loads.
        #[serde(skip_serializing_if = "Option::is_none")]
        stored: Option<Vec<StoredBits>>,
        /// For a load: uses, limits, RMW preservation and unused bits.
        #[serde(skip_serializing_if = "Option::is_none")]
        reads: Option<ReadUses>,
    },
    /// A function that cannot be analyzed; its accesses are unknown.
    Blocked {
        function: LibraryFunction,
        reason: FunctionBlock,
    },
    /// Code no function is selected or analyzed from.
    Gap {
        input: u64,
        object: Option<ObjectId>,
        reason: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignatureAuditIncomplete {
    pub function: LibraryFunction,
    pub reason: Error,
}

/// A header disagrees with a linked body's computed argument use. Diagnostic
/// only: neither the body nor calls to it receive the header contract.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RomSignatureDiagnostic {
    pub function: LibraryFunction,
    pub signature: String,
    pub declaration: String,
    pub register: u8,
    pub usage: ReadUse,
}

/// One Exact source-to-sink contradiction, retained even when other functions conflict.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignatureConflict {
    pub function: LibraryFunction,
    pub signature: String,
    pub declaration: Option<String>,
    pub origin: SignatureOrigin,
    pub usage: ReadUse,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum SignatureOrigin {
    Argument {
        register: u8,
    },
    Result {
        site: u64,
        register: u8,
        callee: Option<CallTarget>,
    },
}
impl SignatureConflict {
    pub fn description(&self) -> String {
        let source = match &self.origin {
            SignatureOrigin::Argument { register } => {
                format!("entry a{}", register.saturating_sub(10))
            }
            SignatureOrigin::Result { site, register, .. } => format!(
                "absent result a{} of call +{site:#x}",
                register.saturating_sub(10)
            ),
        };
        format!(
            "function {}: signature {} ({:?}): {source} -> {:?}, bits {:#010x}, Exact",
            String::from_utf8_lossy(self.function.name.as_deref().unwrap_or(b"?")),
            self.signature,
            self.declaration,
            self.usage.sink,
            self.usage.bits
        )
    }
}

/// Why analyzed functions are partial. Each count is the number of partial
/// functions with that cause, so a function with several counts under each;
/// every partial function has at least one, `other` when none of the named
/// causes explains it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartialCauses {
    /// Code the decoder could not read.
    pub decoding: u64,
    /// Control flow the graph could not follow: an unexpanded indirect jump
    /// or conflicting instruction boundaries.
    pub control_flow: u64,
    /// Relocations the analysis could not resolve.
    pub references: u64,
    /// Calls whose callee is not analyzed: registers and memory after them
    /// are unknown. Common, and no gap in the function's own code.
    pub opaque_calls: u64,
    /// Values whose alternatives exceeded their bound.
    pub value_limits: u64,
    /// Functions whose expression pool was exhausted. Omitted when zero so
    /// reports without this degradation keep their existing encoding.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub expression_limits: u64,
    /// Partial for no named cause.
    pub other: u64,
}

impl PartialCauses {
    /// Add `other`'s counts.
    pub fn add(&mut self, other: PartialCauses) {
        self.decoding += other.decoding;
        self.control_flow += other.control_flow;
        self.references += other.references;
        self.opaque_calls += other.opaque_calls;
        self.value_limits += other.value_limits;
        self.expression_limits += other.expression_limits;
        self.other += other.other;
    }
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// Functions whose summary is unavailable, separated by the cause of absence.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SummaryUnavailableCounts {
    pub no_proof: u64,
    pub local_budget: u64,
}
impl SummaryUnavailableCounts {
    pub fn record(&mut self, outcome: SummaryOutcome<()>) {
        match outcome {
            SummaryOutcome::Available(()) => {}
            SummaryOutcome::NoProof => self.no_proof += 1,
            SummaryOutcome::LocalBudgetExceeded(_) => self.local_budget += 1,
        }
    }
}

/// Functions in each computed-summary outcome, counted once per final visit.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SummaryOutcomeCounts {
    pub available: u64,
    pub no_proof: u64,
    pub local_budget: u64,
}
impl SummaryOutcomeCounts {
    pub fn record(&mut self, outcome: SummaryOutcome<()>) {
        match outcome {
            SummaryOutcome::Available(()) => self.available += 1,
            SummaryOutcome::NoProof => self.no_proof += 1,
            SummaryOutcome::LocalBudgetExceeded(_) => self.local_budget += 1,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterAccessSummary {
    /// Functions whose read-use or stored-provenance pass exhausted its local budget.
    pub flow_local_budget_functions: u64,
    /// Computed summaries, counted only when corpus summary production is enabled.
    pub summary_outcomes: SummaryOutcomeCounts,
    pub rom_signature_summary_unavailable_reasons: SummaryUnavailableCounts,
    pub signature_audit_incomplete_reasons: SummaryUnavailableCounts,
    /// Distinct source bits per selected load with a sink removed directly by a signature.
    pub contract_narrowed_bits: u64,
    /// Distinct source bits per selected load whose computed May argument use was removed.
    pub contract_may_narrowed_bits: u64,
    pub signature_conflicts: Vec<SignatureConflict>,
    /// Source-register/sink events, including both Exact and May precision.
    pub rom_signature_diagnostics: Vec<RomSignatureDiagnostic>,
    pub rom_signature_diagnostic_count: u64,
    /// Diagnostics of executable inputs reuse the original summary pass;
    /// unavailable summaries
    /// stay explicit and never become a contract audit or error.
    pub rom_signature_summary_unavailable: Vec<SignatureAuditIncomplete>,
    /// Audits that could not reach a fixed point within the existing resource bounds.
    pub signature_audit_incomplete: Vec<SignatureAuditIncomplete>,
    /// Explicit candidate intervals; empty selects every numeric address.
    pub ranges: Vec<ImageRegion>,
    pub functions: u64,
    /// Analyzed functions whose coverage or value semantics are incomplete.
    pub partial_functions: u64,
    /// `partial_functions` by cause.
    pub partial_causes: PartialCauses,
    pub blocked_functions: u64,
    pub gaps: u64,
    /// Memory-address observations plus the selected call-result words.
    pub observations: u64,
    pub unresolved_addresses: u64,
    /// Unresolved addresses with an indexed progression.
    pub indexed_addresses: u64,
    /// The `results` of the summary and audit failures above, by limit
    /// reason. They belong to no emitted record, so a projection of the
    /// records adds them; they are not part of the report.
    #[serde(skip)]
    pub summary_failure_results: oer_analysis_riscv_model::AnalysisLimited,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_indexed_address_finds_the_index_of_each_reachable_address() {
        let descending = IndexedAddress {
            base: 0x2010_54fc,
            stride: -0x7c,
            count: None,
            parameter: None,
        };
        assert_eq!(descending.at(3), Address::new(0x2010_5388));
        assert_eq!(descending.index_of(Address::new(0x2010_5388)), Some(3));
        // An unbounded index wraps: every address its stride's power of two
        // divides the distance to is reachable, here every word.
        let wrapped = descending.index_of(Address::new(0x2010_538c)).unwrap();
        assert_eq!(descending.at(wrapped), Address::new(0x2010_538c));
        let queues = IndexedAddress {
            count: Some(8),
            parameter: None,
            ..descending
        };
        assert_eq!(
            queues.index_of(Address::new(0x2010_538c)),
            None,
            "between elements"
        );
        assert!(queues.may_reach_word(Address::new(0x2010_5388)));
        assert!(!queues.may_reach_word(Address::new(0x2010_538c)));
        // An even stride reaches only addresses its power of two divides.
        let even = IndexedAddress {
            base: 0x100,
            stride: 12,
            count: Some(4),
            parameter: None,
        };
        assert_eq!(even.index_of(Address::new(0x124)), Some(3));
        assert_eq!(
            even.index_of(Address::new(0x130)),
            None,
            "index four is out of bound"
        );
        assert_eq!(even.index_of(Address::new(0x106)), None);
        // An odd stride reaches every address within an unbounded index.
        let odd = IndexedAddress {
            base: 0,
            stride: 3,
            count: None,
            parameter: None,
        };
        assert_eq!(
            odd.at(odd.index_of(Address::new(0x2010_0001)).unwrap()),
            Address::new(0x2010_0001)
        );
    }

    #[test]
    fn absent_wiring_keeps_inventory_diagnostic_text() {
        let sink = ReadSink::CallArgument {
            site: 4,
            register: 10,
            callee: None,
            shift: None,
        };
        assert_eq!(
            format!("{sink:?}"),
            "CallArgument { site: 4, register: 10, callee: None }"
        );
        let shifted = ReadSink::CallArgument {
            site: 4,
            register: 10,
            callee: None,
            shift: Some(-4),
        };
        assert_eq!(
            format!("{shifted:?}"),
            "CallArgument { site: 4, register: 10, callee: None, shift: Some(-4) }"
        );
    }
}
