//! Function analysis values and ISA port, with explicit object/address identity.
use crate::*;

/// Where a function's code or a section's data starts, in the space its
/// file gives: a linked image's address, or a place in a relocatable
/// object's section. The space a reader then holds the function's
/// positions in is chosen once, by matching this.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CodeStart {
    Image(Address<Image>),
    Section(Address<Section>),
}

impl CodeStart {
    /// The start as the analysis's records hold a position: a number of
    /// either space.
    pub fn get(self) -> u32 {
        match self {
            Self::Image(at) => at.get(),
            Self::Section(at) => at.get(),
        }
    }
}

/// Immutable load bytes in the selected image's virtual address space. The
/// caller owns the borrowed view. Mutable, unmapped and ambiguous bytes are unknown.
pub trait ImageMemory {
    /// Identity of the immutable captured image, when available. This is a
    /// freshness scope, not a source of address bounds or memory semantics.
    fn capture_id(&self) -> Option<u64> {
        None
    }
    fn read_constant(
        &self,
        address: Address<Image>,
        bytes: &mut [u8],
        control: &mut Work,
    ) -> Result<bool>;
    /// The index of the caller's declaration that `read_constant` reads for
    /// `[address, address + length)`, if one does.
    fn declaration(&self, _address: Address<Image>, _length: Offset) -> Option<DeclarationIndex> {
        None
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodeRange {
    pub start: u64,
    pub length: u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FunctionCoverage {
    pub decoding: bool,
    pub control_flow: bool,
    pub references: bool,
}
impl Default for FunctionCoverage {
    fn default() -> Self {
        Self {
            decoding: true,
            control_flow: true,
            references: true,
        }
    }
}
impl FunctionCoverage {
    pub fn complete(self) -> bool {
        self.decoding && self.control_flow && self.references
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReferenceTarget {
    pub binding: u8,
    pub definition: SymbolDefinition,
    pub symbol: SymbolId,
    #[serde(with = "crate::symbol_name")]
    pub name: Vec<u8>,
    pub section: Option<u32>,
    pub offset: u64,
    pub symbol_type: u8,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FunctionRelocation {
    pub section: u32,
    pub index: u64,
    pub offset: u64,
    pub relocation_type: u32,
    pub addend: Option<i64>,
    pub target: std::sync::Arc<ReferenceTarget>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReferenceKind {
    Call,
    Branch,
    Address,
    Metadata,
    Unknown,
}
#[derive(Clone, Debug)]
pub struct NormalizedReference {
    pub kind: ReferenceKind,
    pub target: std::sync::Arc<ReferenceTarget>,
    pub addend: Option<i64>,
    pub paired: Option<(u32, u64)>,
    pub known: bool,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(into = "FlowRecord")]
/// `link` identifies the ABI link registers x1/x5, not every nonzero destination.
pub enum InstructionFlow {
    Next,
    Branch {
        displacement: i32,
    },
    Jump {
        displacement: i32,
        link: bool,
    },
    /// A jump through a register that is not a return.
    Indirect {
        base: Reg,
        offset: i32,
        link: bool,
    },
    /// A return to the caller: a jump through the link register `base` at
    /// offset zero that writes no register (`rd` is `x0`), or a stack form
    /// that returns through it. The decoder answers it
    /// (`oer_tools_analysis_riscv_decode::Flow::Return`), so no consumer
    /// tests registers.
    Return {
        base: Reg,
    },
    /// A return from a trap (`mret`, `sret`, `dret`): it leaves the
    /// function as a return does. Where control goes (the trap's saved
    /// `epc`) the analysis does not claim.
    TrapReturn,
    /// Illegal-instruction trap; continuation depends on image trap semantics.
    Trap,
    Stop,
}

/// An instruction's flow as a record writes it: a register by its number.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum FlowRecord {
    Next,
    Branch { displacement: i32 },
    Jump { displacement: i32, link: bool },
    Indirect { base: u8, offset: i32, link: bool },
    Return { base: u8 },
    TrapReturn,
    Trap,
    Stop,
}

impl From<InstructionFlow> for FlowRecord {
    fn from(flow: InstructionFlow) -> Self {
        match flow {
            InstructionFlow::Next => Self::Next,
            InstructionFlow::Branch { displacement } => Self::Branch { displacement },
            InstructionFlow::Jump { displacement, link } => Self::Jump { displacement, link },
            InstructionFlow::Indirect { base, offset, link } => Self::Indirect {
                base: base.number(),
                offset,
                link,
            },
            InstructionFlow::Return { base } => Self::Return {
                base: base.number(),
            },
            InstructionFlow::TrapReturn => Self::TrapReturn,
            InstructionFlow::Trap => Self::Trap,
            InstructionFlow::Stop => Self::Stop,
        }
    }
}

impl InstructionFlow {
    /// The base register, offset and link of a jump through a register, a
    /// return included.
    pub const fn through_register(self) -> Option<(Reg, i32, bool)> {
        match self {
            Self::Indirect { base, offset, link } => Some((base, offset, link)),
            Self::Return { base } => Some((base, 0, false)),
            _ => None,
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct DecodedOp {
    pub length: u8,
    pub text: String,
    pub flow: InstructionFlow,
}
/// Structural classification when the semantic decoder does not model an encoding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UnsupportedFlow {
    NonControl,
    Indirect,
    Unknown,
}
/// Receives captured bytes/structural records only. No project, filesystem or discovery authority.
pub trait FunctionDecoder {
    /// Unknown is mandatory unless the ISA proves the encoding's control class.
    fn unsupported_flow(&self, _bytes: &[u8]) -> UnsupportedFlow {
        UnsupportedFlow::Unknown
    }
    fn decode(&self, bytes: &[u8]) -> Option<DecodedOp>;
    /// `all` is the complete section table sorted by offset, preserving physical IDs.
    fn reference(
        &self,
        relocation: &FunctionRelocation,
        all: &[FunctionRelocation],
        section: u32,
        control: &mut Work,
    ) -> Result<NormalizedReference>;
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum FunctionRecord {
    ImageContext {
        capture_id: u64,
        extent: CodeRange,
    },
    /// Boxed so a supplementary proof does not enlarge every ordinary record.
    AlignedValue {
        fact: Box<AlignedValue>,
    },
    /// A finite superset of byte-store addresses, proved by the common value
    /// pass from instruction semantics and every incoming CFG edge. Offsets
    /// use RV32 wrapping addition; contents still come from MemoryAccess.
    StoreAddressRange {
        offset: u64,
        initial: AbstractValue,
        first_offset: u32,
        count: u8,
        proof: AlignmentLoopProof,
    },
    Fence {
        offset: u64,
        fm: u8,
        predecessor: u8,
        successor: u8,
    },
    Condition {
        offset: u64,
        test: Comparison,
        left: AbstractValue,
        right: AbstractValue,
    },
    Expression {
        id: u32,
        offset: u64,
        expression: Expression,
    },
    /// Register state before the transfer instruction: a call or tail call,
    /// a jump to a target outside the function, an image's jump to local
    /// targets the graph does not expand, and a relocatable object's jump
    /// the graph leaves without a target. A table dispatch is a `Dispatch`
    /// record. Its architectural write is a separate `Value` fact and must
    /// precede callee-entry substitution.
    CallInputs {
        offset: u64,
        registers: Vec<AbstractValue>,
    },
    /// Canonical register state at a normal return. In particular, this
    /// records the machine-established sp of a stack-installation routine.
    ReturnInputs {
        offset: u64,
        registers: Vec<AbstractValue>,
    },
    ReturnValue {
        offset: u64,
        low: AbstractValue,
        high: AbstractValue,
    },
    /// An indirect jump through a table: its target is the word loaded from
    /// `base + (index << scale) + displacement`, with the load, addition and
    /// scaling on the jump's unique predecessor chain. `base` is the value
    /// the addition reads, a constant, an image address or an object's
    /// symbol; `index` is the value the scaling reads, possibly unknown.
    /// A base the block or a loop's
    /// preheader forms gives the same record on every pass.
    Dispatch {
        offset: u64,
        base: AbstractValue,
        index: AbstractValue,
        scale: u8,
        /// Immediate byte displacement of the table load.
        displacement: i32,
    },
    /// A call or out-of-function jump. A resolved target does not prove returns
    /// or effects; unresolved transfers remain visible.
    Transfer {
        offset: u64,
        target: AbstractValue,
        call: bool,
    },
    Value {
        offset: u64,
        register: u8,
        value: AbstractValue,
        relocation: Option<RelocationSite>,
    },
    MemoryAccess {
        offset: u64,
        access: MemoryKind,
        width: u8,
        address: AbstractValue,
        /// Value written, absent for reads. Unknown for an unmodeled atomic result.
        value: Option<AbstractValue>,
        relocation: Option<RelocationSite>,
    },
    SemanticGap {
        offset: u64,
        reason: SemanticGapReason,
    },
    /// The load at `offset` read the caller's declaration `declaration`
    /// (its index), not the image's bytes.
    DeclaredRead {
        offset: u64,
        declaration: u32,
    },
    Instruction {
        offset: u64,
        bytes: Vec<u8>,
        decoded: DecodedOp,
    },
    Block {
        id: u64,
        start: u64,
        end: u64,
    },
    Edge {
        from: u64,
        target: Option<u64>,
        relation: EdgeKind,
        external: bool,
    },
    Reference {
        raw: Box<FunctionRelocation>,
        reference_kind: ReferenceKind,
        target: std::sync::Arc<ReferenceTarget>,
        addend: Option<i64>,
        paired: Option<(u32, u64)>,
        known: bool,
    },
    Gap {
        start: u64,
        length: u64,
        reason: GapReason,
    },
}

/// A unit-stride loop entered through its alignment test before any store.
/// With mask = 2^k - 1, the nonzero residue decreases its distance to the
/// next alignment on each iteration, including across the RV32 boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AlignmentLoopProof {
    pub header: u64,
    pub guard: u64,
    pub back_edge: u64,
    pub step: u64,
    pub entry_edge: u64,
    pub pointer: u8,
    pub mask: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ValuePoint {
    Edge { from: u64, target: u64 },
    Entry { offset: u64 },
}
/// Derived equality at an explicit control point, NOT an architectural
/// register write. `value` is (initial + mask) & !mask in RV32 arithmetic.
/// The shared loop proof also establishes value & mask = 0 and a wrapping
/// displacement from initial in 0..=mask. Expression IDs belong to owner.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AlignedValue {
    pub owner: u64,
    pub point: ValuePoint,
    pub register: u8,
    pub initial: AbstractValue,
    pub value: AbstractValue,
    pub proof: AlignmentLoopProof,
    pub origin: AlignmentValueOrigin,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AlignmentValueOrigin {
    LoopExit,
    ZeroResidue,
    Propagation,
    /// Intersection of all incoming paths in the existing local graph.
    AllIncoming,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EdgeKind {
    Taken,
    Fallthrough,
    Jump,
    Call,
    PossibleContinuation,
    Indirect,
    Return,
    Trap,
    Stop,
    Conflict,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GapReason {
    Unvisited,
    UnsupportedInstruction,
    ConflictingBoundary,
    DeclaredData,
}
pub trait FunctionSink {
    fn record(&mut self, record: &FunctionRecord, control: &mut Work) -> Result<()>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SymbolDefinition {
    Null,
    Undefined,
    Section,
    Absolute,
    Common,
    Other,
}

#[cfg(test)]
mod flow_record_tests {
    use super::*;

    #[test]
    fn a_flow_s_record_writes_its_register_by_number() {
        let flows = [
            InstructionFlow::Indirect {
                base: Reg::A0,
                offset: 4,
                link: true,
            },
            InstructionFlow::Return { base: Reg::RA },
            InstructionFlow::Jump {
                displacement: -8,
                link: false,
            },
            InstructionFlow::Next,
        ];
        assert_eq!(
            serde_json::to_string(&flows).unwrap(),
            r#"[{"kind":"indirect","base":10,"offset":4,"link":true},{"kind":"return","base":1},{"kind":"jump","displacement":-8,"link":false},{"kind":"next"}]"#
        );
    }
}
