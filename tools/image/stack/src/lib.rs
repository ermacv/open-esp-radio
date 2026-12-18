//! Worst-case stack bounds of a static RV32 image from its machine code,
//! with the companions it calls into, such as the chip's ROM ELF.
//!
//! Every function is a defined code symbol of the image. Its frame is the
//! compiler's `.stack_sizes` entry, cross-checked with the deepest entry-relative
//! `sp` the bounded value analysis of `oer-tools-analysis-riscv-analysis` observes; a function
//! without an entry takes the observed depth only when its control-flow graph
//! is complete. Its callees are every direct call and out-of-function jump of a
//! linear sweep over its whole extent, which also reaches code behind jump
//! tables the control-flow graph does not expand, plus the transfers whose
//! target the value analysis resolves. A transfer through `table[index]`
//! reaches each entry of the table when its length is exact: a bounds check
//! or mask on the index, or the size of a data object the table starts in an
//! unwritable section, such as an interrupt handler table. The sweep already
//! covers a jump's entries inside the function; a table of unknown length
//! stays unresolved. A function's bound is its frame or, if
//! deeper, a callee's bound below the `sp` of the transfer that reaches it: the
//! value analysis's depth at that site, or the whole frame at a site it did not
//! reach; a frame the code realigns adds the realignment's slack to its
//! record. It never underestimates the code it reaches.
//!
//! Bounds fail closed: a root has a number only when nothing it reaches is
//! unresolved. Otherwise [`Bound::reasons`] counts what is, by reason, and
//! [`Reason::needs`] names the proof that would close it.
#![expect(
    clippy::allow_attributes_without_reason,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::allow_attributes,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![cfg_attr(
    not(test),
    expect(
        clippy::wildcard_imports,
        reason = "host tool: the rule covers the code an image reaches"
    )
)]
#![expect(
    clippy::use_debug,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::else_if_without_else,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::match_wildcard_for_single_variants,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::unwrap_in_result,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::cast_lossless,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::cast_possible_truncation,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::cast_possible_wrap,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::cast_sign_loss,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
#![expect(
    clippy::arithmetic_side_effects,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "host tool: the ban covers the code an image reaches"
)]

pub mod archive;
mod cha;
pub mod classes;
mod contexts;
mod dwarf;
mod image;
mod interrupts;
pub mod jump_tables;
mod loops;
pub mod profile;
mod recursion;
mod relocations;
mod resolutions;
pub mod set;
pub mod stretch;
mod summaries;
mod sweep;
pub mod taken;
mod tasks;
mod trap;
mod trap_semantics;
mod wakers;

use oer_portable_address_space::{Address, Image, Offset};
use oer_tools_analysis_riscv_decode::Reg;
use oer_tools_analysis_riscv_model::{
    CallBehavior, CodeRange, Error, ErrorCode, FunctionRecord, JumpDispatch, Result, Work,
};
use oer_tools_analysis_riscv_program::facts::ImageFacts;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub use cha::{
    AddressUseAudit, FunctionPointerAudit, FunctionPointerType, PcRelativeUse, StorageEvidence,
    TypeFacts, TypedStore, UnknownUse, audit_function_addresses, function_pointer_resolutions,
    location_queries,
};
pub use contexts::{HartStack, LevelStack, Stacks, Vector, exception_copies, interrupt_stacks};
pub use dwarf::locations::LocationQueries;
pub use dwarf::{Dwarf, Lines, Marked, Returned, read as read_debug, read_locations};
use image::ReadOnlyTables;
pub use image::{Function, stack_sizes};
pub use interrupts::{
    Class, Field, Kind, TableEntry, TableLayout, TaskLayout, interrupt_table, level_task_table,
};
pub use oer_tools_analysis_riscv_analysis::TrapSemantics;
use oer_tools_analysis_riscv_analysis::{
    JumpTableSource, KnownJump, ProvenTables, RecognizedTables,
};
pub use relocations::taken_addresses;
pub use resolutions::{Assumption, Fact, Place, Refused, Resolution, Resolutions, task_poll_sites};
pub use summaries::{Summary, parse as parse_summaries};
pub use sweep::{LevelDrop, Load, TableBase, TableDispatch, TargetSource, Transfer, TransferKind};
pub use tasks::{TASK_POLL_MARK, task_poll_resolutions};
pub use trap::{ENTRY_RECORD, TrapEntry, interrupt_entry, trap_entry, vector_table};
pub use trap_semantics::{TrapFact, TrapFailure, prove_traps};
pub use wakers::waker_vtable;

/// The common image-derived resolutions and the executor's waker vtable.
#[derive(Clone, Debug, Default)]
pub struct ImageResolutions {
    pub resolutions: Resolutions,
    /// The image's one waker vtable's four functions ([`waker_vtable`]):
    /// what a waker call reaches.
    pub waker_vtable: Option<[Address<Image>; 4]>,
}

/// The common image-derived resolutions. Reuses the already captured ELF,
/// analysis and typed DWARF; callers add platform interrupt routing facts.
/// The executor's waker vtable, when the image has one, requires the
/// executor's task poll boundaries ([`task_poll_resolutions`]).
pub fn image_resolutions(
    image: &ImageFacts<'_>,
    analysis: &Analysis,
    dwarf: &Dwarf,
    types: &TypeFacts,
    control: &mut Work,
) -> Result<ImageResolutions> {
    let waker_vtable = waker_vtable(image, dwarf, types, analysis, control)?;
    let audit = audit_function_addresses(image, analysis, types, control)?;
    let mut resolutions = function_pointer_resolutions(&audit, control)?;
    resolutions.extend(task_poll_resolutions(
        analysis,
        dwarf,
        waker_vtable.is_some(),
        control,
    )?);
    Ok(ImageResolutions {
        resolutions,
        waker_vtable,
    })
}

/// Where a function's frame comes from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameSource {
    /// The compiler's `.stack_sizes` entry, equal to or above the observed depth.
    StackSizes,
    /// The deepest observed `sp` of a complete control-flow graph.
    Observed,
    /// A reviewed summary of a companion function the machine code alone
    /// does not bound.
    Summary,
}

/// What the analysis established about one function.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FunctionFacts {
    pub function: Function,
    /// Bytes below the entry `sp`, or `None` when no source establishes it.
    pub frame: Option<Offset>,
    pub source: Option<FrameSource>,
    /// The deepest entry-relative `sp` the value analysis observed.
    pub observed: Option<Offset>,
    /// Whether the control-flow graph covered the function without gaps.
    pub complete: bool,
    /// This function reached its local expression capacity.
    pub expression_limited: bool,
    /// Expression-capacity and value-alternative typed events, in that order.
    pub limit_events: [u64; 2],
    /// Every direct self-call constructs inputs that execute no further
    /// direct self-call, proved from instructions and stack payload bytes.
    pub terminal_recursive_callees: bool,
    /// Direct calls and out-of-function jumps, by site.
    pub transfers: Vec<Transfer>,
    /// The indirect sites whose targets the machine code itself gives, by
    /// site: their [`Self::transfers`] carry the targets.
    pub code_facts: BTreeMap<Address<Image>, CodeFact>,
    /// Bytes below the entry `sp` at each transfer the value analysis
    /// reached; a transfer it did not reach is taken at the whole frame.
    pub site_depths: BTreeMap<Address<Image>, Offset>,
    /// The exact argument registers `a0..a7` at each direct call the value
    /// analysis reached, by site; `None` where a value is not exact.
    pub call_arguments: BTreeMap<Address<Image>, [Option<u32>; 8]>,
    /// The base of the table each unresolved transfer loads its target
    /// from as `table[index]`, where it is known, by site.
    pub table_bases: BTreeMap<Address<Image>, Address<Image>>,
    /// Its dispatches through a compiler's jump table at a constant of the
    /// sweep's linear facts, by site: with [`Self::table_bases`], what
    /// [`jump_tables`] checks a table by.
    pub jump_tables: Vec<TableDispatch>,
    /// The exact integer registers at each unresolved transfer the value
    /// analysis reached, by site.
    pub unresolved_registers: BTreeMap<Address<Image>, [Option<u32>; 32]>,
    /// Instructions that can lower the interrupt level, by site.
    pub level_drops: Vec<(Address<Image>, LevelDrop)>,
    /// Writes of `mcause` or `mintthresh`, by site and CSR.
    pub trap_state_writes: Vec<(Address<Image>, u16)>,
    /// Floating-point instructions and floating-point CSR accesses, by site.
    pub float_sites: Vec<Address<Image>>,
    /// What the analysis could not follow in the function's own code, by
    /// site, besides its unresolved transfers: an encoding the decoder
    /// refuses ([`Reason::Undecoded`]), a resolved target a refused summary
    /// leaves out ([`Reason::SummaryOmits`]), or a jump through `t0` that is
    /// no return by rule 3 ([`Reason::IndirectJump`]). Each leaves every
    /// bound that reaches the function partial.
    pub holes: Vec<(Address<Image>, Reason)>,
    /// Calls that link `t0` (x5), by site in ascending order: the psABI's
    /// preserved-register contract holds across one only when its callee
    /// [keeps `sp`](Self::keeps_sp).
    pub alternate_links: Vec<Address<Image>>,
    /// Its jumps through `t0` with what rule 3 asks of the function itself,
    /// where it has one ([`AlternateReturn`]).
    pub alternate_return: Option<AlternateReturn>,
    /// The complete control-flow graph never moves `sp` from its entry
    /// value, so the function returns with `sp` where it found it through
    /// whichever register it returns.
    pub keeps_sp: bool,
    /// The function's own control-flow graph, as the value analysis
    /// followed it: each edge from an instruction to one inside the
    /// function, by the two addresses in ascending order; fall-throughs,
    /// both ways of a branch and every entry of a followed jump table
    /// included, a call into the function itself excluded. An indirect jump
    /// the analysis did not follow has no edge ([`loop_head`]).
    pub edges: Vec<(Address<Image>, Address<Image>)>,
}

impl FunctionFacts {
    /// The head of the innermost loop of the function's own graph
    /// ([`Self::edges`]) around `address`, or `None` when no cycle of it
    /// passes there. An indirect jump the analysis did not follow has no
    /// edge: where the function has one, `None` does not say that no loop
    /// passes there.
    pub fn loop_head(&self, address: Address<Image>) -> Option<Address<Image>> {
        loops::head(&self.edges, self.function.address, address)
    }
}

/// A function's jumps through `t0` (`jr t0`) and what rule 3
/// ([`sweep::alternate_return`]) asks of the function itself: whether it
/// writes `t0`, and its ways out (its returns, through any register, and its
/// tail transfers). Who enters it the image answers.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AlternateReturn {
    pub sites: Vec<Address<Image>>,
    pub writes_t0: bool,
    pub exits: usize,
}

/// How the machine code itself gives an indirect site's targets, with no
/// fact from outside it and no assumption.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum CodeFact {
    /// A table of exactly known entries: the link's relocations, a sized
    /// data object, or a bounds check or mask on the index.
    JumpTable,
    /// The value analysis: the target register holds known values at the
    /// site on every path.
    ValueAnalysis,
}

/// What an indirect site a bound's walk took reaches, and how its targets
/// are known.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TakenSite {
    /// The distinct functions (or exits) the site reaches.
    pub targets: usize,
    pub source: SiteSource,
}

/// Where a taken indirect site's targets come from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SiteSource {
    /// The machine code itself.
    Code(CodeFact),
    /// Facts outside the machine code ([`Resolutions`]); each names what it
    /// assumes ([`Fact::assumption`]).
    Facts(BTreeSet<Fact>),
}

impl SiteSource {
    /// What the site's targets assume: none for the machine code's own.
    pub fn assumptions(&self) -> BTreeSet<Assumption> {
        match self {
            Self::Code(_) => BTreeSet::new(),
            Self::Facts(facts) => facts.iter().filter_map(|fact| fact.assumption()).collect(),
        }
    }
}

/// Why a reachable site or function leaves a bound unknown.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Reason {
    /// An indirect call through a pointer the frame keeps across calls,
    /// which the local value analysis does not follow.
    StackSlotCall,
    /// An indirect call through a loaded vtable entry or function pointer.
    LoadedCall,
    /// An indirect call through another register value.
    RegisterCall,
    /// An indirect jump that is not a table of known length: a tail call
    /// through a pointer, such as `core::fmt::write` to `write_str`, or a
    /// `match` whose jump table no bounds check limits.
    IndirectJump,
    /// A transfer to an address outside the image's code: ROM.
    OutsideImage,
    /// A transfer inside a function's extent, not at its entry.
    IntoFunction,
    /// A transfer into the image's code that lies in no function: a label
    /// without a type and a size, outside every sized function.
    OutsideFunctions,
    /// A function without a frame record and with an incomplete control-flow
    /// graph: hand-written assembly.
    Unframed,
    /// A call-graph cycle.
    Recursion,
    /// An indirect site whose facts found no target and do not prove it
    /// reaches none: a waker call without vtables, a field without candidates.
    NoCandidate,
    /// An encoding inside a function the decoder does not know and that is
    /// not known to transfer no control: it may be a call or a jump the
    /// sweep cannot see, such as a custom opcode. A Zcmt table jump is no
    /// reason: it refuses the analysis.
    Undecoded,
    /// An encoding the decoder knows whose extensions, `needs`, the image
    /// does not declare: assembly, or code built with other flags. It may
    /// be a call or a jump the sweep does not follow.
    OutsideSet {
        needs: oer_tools_analysis_riscv_decode::Extensions,
    },
    /// A transfer whose target the machine code resolves, which the
    /// reviewed summary of its function does not name: the summary is
    /// refused and the function keeps its machine code's facts.
    SummaryOmits,
    /// A call outside the psABI's preserved-register contract: one that
    /// links `t0` (x5), as millicode does (`__riscv_save_N` returns with
    /// `sp` lowered by its frame), to a callee whose own code does not
    /// prove it returns with `sp` at its entry value.
    UnpreservedCall,
    /// An indirect site whose function's MIR closure names no class with a
    /// member in the image (`tasks/628`): the compiler's classes found no
    /// target for it, whatever another fact gives it.
    NoClassMember,
    /// An indirect site the compiler's classes resolve to a function that
    /// is no function of the image's one waker vtable: a call through a
    /// function pointer or a trait object. "Static call graph" admits an
    /// indirect call only through the waker vtable, the generated interrupt
    /// table and a compiler jump table, and a site the machine code itself
    /// resolves; the classes answer for themselves, so another fact does
    /// not lift the refusal.
    ClassBeyondWaker,
    /// An indirect site, an unread offset or a return through `t0` that is
    /// no return by rule 3, in a function of the toolchain's archive that a
    /// function's closure reaches or that the image holds (`tasks/628`,
    /// rules 2 and 3).
    PrebuiltSite,
    /// A code address the image holds that is no member of a class, no
    /// declared root or bound and made by no archive function: the census
    /// refuses it, and with it every bound.
    Unexplained,
    /// A form that would make a function pointer from what holds none, in
    /// the compiler's facts: every bound is refused.
    Forged,
    /// A crate of the link whose compiler facts are missing, unreadable or
    /// of another build: every bound is refused.
    FactsMissing,
    /// A compiler's jump table (a `.LJTI` label) that its structure does
    /// not place in one function, read by that function's dispatch alone
    /// ([`jump_tables`]): every bound is refused.
    JumpTable,
}

impl Reason {
    /// The proof that would resolve a site or function of this reason under
    /// the analysis's rules. It is a hint for the reader, not a status: the
    /// site stays unresolved, and the hint names no stage that will close it.
    pub fn needs(self) -> &'static str {
        match self {
            Reason::StackSlotCall => {
                "known targets in the frame slot on every path, kept across the calls between \
                 its store and the call"
            }
            Reason::LoadedCall => {
                "a read-only table with a constant base and an exact length, known values of \
                 the loaded word on every path, the waker vtable census, or a static field's \
                 function type"
            }
            Reason::RegisterCall => "known values in the target register on every path",
            Reason::NoClassMember => {
                "a class of the function's indirect calls with a member in the image, or the \
                 machine site resolved by its own code"
            }
            Reason::ClassBeyondWaker => {
                "a call through the waker vtable, the generated interrupt table or a jump \
                 table, or a target the machine code proves: no function pointer chosen at \
                 run time and no trait object (CLAUDE.md, Static call graph)"
            }
            Reason::PrebuiltSite => {
                "an archive function without indirect sites or unread offsets, whose return \
                 through `t0` holds rule 3's three conditions"
            }
            Reason::Unexplained => {
                "the address as a member of a class, a declared root or bound, or made by an \
                 archive function"
            }
            Reason::Forged => "no forging form in the compiler's facts",
            Reason::FactsMissing => "every crate of the link with its current compiler facts",
            Reason::JumpTable => {
                "every word inside one function, swept whole, that alone makes the table's \
                 address and dispatches through it at exactly that address"
            }
            Reason::IndirectJump => {
                "a table of exact length (a bounds check, a mask or a read-only object), or \
                 known targets on every path"
            }
            Reason::OutsideImage => "the target's code analysed as a companion executable (ROM)",
            Reason::IntoFunction => {
                "a function entry at the target address; no rule bounds a transfer into a \
                 function's middle"
            }
            Reason::OutsideFunctions => {
                "a function symbol (a type and a size) whose entry is the target address"
            }
            Reason::Unframed => {
                "a `.stack_sizes` record, or a complete control-flow graph for an observed frame"
            }
            Reason::Recursion => {
                "a proof that each direct self-call reaches no further self-call; indirect and \
                 mutual recursion have no rule"
            }
            Reason::NoCandidate => {
                "a fact that names at least one target, or a proof that the site reaches none"
            }
            Reason::Undecoded => {
                "the encoding decoded, or a summary of the function that names every callee"
            }
            Reason::OutsideSet { .. } => {
                "the image's code within the set it declares, or the image declaring what its \
                 code holds"
            }
            Reason::SummaryOmits => "the target among the calls of the function's summary",
            Reason::UnpreservedCall => {
                "a callee whose complete graph never moves `sp`, or a summary of the calling \
                 function"
            }
        }
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Reason::OutsideSet { needs } = self {
            return write!(
                f,
                "encoding outside the image's declared set, needing {needs:?}"
            );
        }
        f.write_str(match self {
            Reason::StackSlotCall => "indirect call through a stack slot",
            Reason::LoadedCall => "indirect call through a loaded pointer",
            Reason::RegisterCall => "indirect call through a register",
            Reason::IndirectJump => "indirect jump out of a function",
            Reason::OutsideImage => "transfer outside the image",
            Reason::IntoFunction => "transfer into a function's middle",
            Reason::OutsideFunctions => "transfer to code in no function",
            Reason::Unframed => "function without a frame",
            Reason::Recursion => "recursion",
            Reason::NoCandidate => "indirect site whose facts found no target",
            Reason::Undecoded => "encoding the decoder does not know",
            Reason::OutsideSet { .. } => "encoding outside the image's declared set",
            Reason::SummaryOmits => "resolved target its function's summary leaves out",
            Reason::UnpreservedCall => "call outside the psABI's preserved-register contract",
            Reason::NoClassMember => "indirect site whose classes have no member in the image",
            Reason::ClassBeyondWaker => {
                "indirect call through a function pointer or a trait object, outside the waker \
                 vtable"
            }
            Reason::PrebuiltSite => "archive function the compiler's facts cannot class",
            Reason::Unexplained => "code address the census cannot place",
            Reason::Forged => "forging form in the compiler's facts",
            Reason::FactsMissing => "crate of the link without its compiler facts",
            Reason::JumpTable => "compiler's jump table its structure does not place",
        })
    }
}

/// A root's worst-case bound, or why it has none.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Bound {
    pub root: Address<Image>,
    /// Bytes below the root's entry `sp` on its deepest path; `None` unless
    /// nothing the root reaches is unresolved.
    pub bytes: Option<Offset>,
    /// Bytes on the deepest path over what is resolved: the bound when
    /// nothing is unresolved, otherwise neither an upper nor a lower bound
    /// (`partial + ?`), since a hole may reach deeper and a path may be
    /// infeasible.
    pub partial: Offset,
    /// What the root reaches that is unresolved, where it is reported (a
    /// site; an unframed function, a cycle or a refused function; the word
    /// that holds an unexplained address; the image) and its reason.
    pub unresolved: Vec<(Place, Reason)>,
    /// Deepest path over what is resolved, root first, with each function's
    /// frame. A partial path when [`Self::bytes`] is `None`.
    pub path: Vec<(Address<Image>, Offset)>,
    /// Instructions that can lower the interrupt level in every function the
    /// root reaches over what is resolved.
    pub level_drops: Vec<(Address<Image>, LevelDrop)>,
    /// What the resolutions the root's walk took assume: a bound with any
    /// is conditional on them.
    pub assumptions: BTreeSet<Assumption>,
    /// Every indirect site the walk took, by site: the facts behind
    /// [`Self::assumptions`] and the machine code's own resolutions.
    pub sites: BTreeMap<Address<Image>, TakenSite>,
    /// Every function the root reaches over what is resolved, the root
    /// included: what checks of a context's code read.
    pub reached: BTreeSet<Address<Image>>,
    /// One actually traversed edge per non-root function, recorded at first
    /// discovery. Shared when interrupt vectors reuse a handler's bound.
    pub predecessors: std::sync::Arc<BTreeMap<Address<Image>, Predecessor>>,
}

/// The first edge by which a root's walk discovered a function.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Predecessor {
    pub caller: Address<Image>,
    pub site: Address<Image>,
}

impl Bound {
    /// One first-discovery witness, root first. Reconstructs parent links;
    /// it never searches the call graph. The root itself has an empty witness.
    pub fn witness(&self, target: Address<Image>) -> Option<Vec<(Address<Image>, Predecessor)>> {
        if !self.reached.contains(&target) {
            return None;
        }
        let mut path = Vec::new();
        let mut at = target;
        while at != self.root {
            if path.len() >= self.predecessors.len() {
                return None;
            }
            let parent = *self.predecessors.get(&at)?;
            path.push((at, parent));
            at = parent.caller;
        }
        path.reverse();
        Some(path)
    }

    /// The unresolved sites and functions, counted by reason.
    pub fn reasons(&self) -> BTreeMap<Reason, usize> {
        let mut counts = BTreeMap::new();
        for (_, reason) in &self.unresolved {
            *counts.entry(*reason).or_insert(0) += 1;
        }
        counts
    }
}

/// Frames, transfers and bounds of one image and its companions.
#[derive(Clone, Debug)]
pub struct Analysis {
    /// Illegal-instruction semantics used for every function.
    pub traps: TrapSemantics,
    pub functions: BTreeMap<Address<Image>, FunctionFacts>,
    /// Address ranges of the executable sections of every analysed ELF.
    pub code: Vec<(Address<Image>, Address<Image>)>,
    /// The summaries this image used: those of the functions it reaches.
    pub summaries: BTreeSet<String>,
}

/// Analyze every function of the static RV32 executable `image` and of the
/// `companions` it calls into, such as the chip's ROM ELF: a transfer from
/// one into another reaches the callee's frame like any other call. No two
/// ELFs may place code at the same address. `summaries` stand for companion
/// functions the machine code alone does not bound ([`Summary`]). The
/// facts it keeps are admitted in `keep`, which the caller holds while it
/// keeps them; what it builds on the way, the value analysis included, is
/// admitted in the same working memory and released with its function. It
/// charges `control`; running out of either fails the analysis with
/// [`ErrorCode::ResourceLimited`].
/// `call_behavior` supplies explicit proofs, such as the [`Dwarf`] facts
/// from [`read_debug`]; pass [`oer_tools_analysis_riscv_model::UnknownCallBehavior`]
/// when no such facts are available.
pub fn analyze(
    image: &ImageFacts<'_>,
    companions: &[&ImageFacts<'_>],
    summaries: &[Summary],
    call_behavior: &dyn CallBehavior,
    control: &mut Work,
) -> Result<Analysis> {
    analyze_with_traps(
        image,
        companions,
        summaries,
        call_behavior,
        TrapSemantics::Unknown,
        control,
    )
}

/// Analyze with an image-wide illegal-instruction fact, established at Unknown
/// by [`prove_traps`] before applying Terminal to any function.
/// An image the analysis' static profile refuses is a refusal of the
/// request to bound it: the stack tool has no other answer for it.
pub(crate) fn outside_profile(outside: oer_tools_analysis_riscv_model::OutsideProfile) -> Error {
    Error::new(ErrorCode::Incompatible, outside.to_string())
}

#[allow(clippy::too_many_arguments)]
pub fn analyze_with_traps(
    image: &ImageFacts<'_>,
    companions: &[&ImageFacts<'_>],
    summaries: &[Summary],
    call_behavior: &dyn CallBehavior,
    traps: TrapSemantics,
    control: &mut Work,
) -> Result<Analysis> {
    let mut analysis = Analysis {
        traps,
        functions: BTreeMap::new(),
        code: Vec::new(),
        summaries: BTreeSet::new(),
    };
    // The image's own functions, for the summaries; released with the call.
    let mut own = None;
    for elf in std::iter::once(image).chain(companions.iter().copied()) {
        let Analysis {
            functions, code, ..
        } = analyze_one(elf, call_behavior, traps, control)?;
        for &(start, end) in &code {
            if analysis
                .code
                .iter()
                .any(|&(other_start, other_end)| start < other_end && other_start < end)
            {
                return Err(Error::new(
                    ErrorCode::Integrity,
                    format!("code at {start:#010x}..{end:#010x} overlaps another ELF's"),
                ));
            }
        }
        for range in code {
            analysis.code.push(range);
        }
        if own.is_none() {
            let mut addresses = BTreeSet::new();
            for &address in functions.keys() {
                addresses.insert(address);
            }
            own = Some(addresses);
        }
        analysis.functions.extend(functions);
    }
    alternate_returns(&mut analysis, image, control)?;
    analysis.summaries =
        summaries::apply(&mut analysis, &own.unwrap_or_default(), summaries, control)?;
    Ok(analysis)
}

/// The facts and executable ranges of one ELF.
fn analyze_one(
    elf: &ImageFacts<'_>,
    call_behavior: &dyn CallBehavior,
    traps: TrapSemantics,
    control: &mut Work,
) -> Result<Analysis> {
    let sizes = image::stack_sizes(elf, control)?;
    let functions = image::observing(elf, call_behavior, traps, control, |observe, control| {
        let mut facts = BTreeMap::new();
        for function in elf.functions() {
            let function = function_facts(elf, function.clone(), &sizes, observe, control)?;
            facts.insert(function.function.address, function);
        }
        Ok(facts)
    })?;
    let mut code = Vec::new();
    for &range in elf.executable_ranges() {
        code.push(range);
    }
    Ok(Analysis {
        traps,
        functions,
        code,
        summaries: BTreeSet::new(),
    })
}

/// The base of the table a transfer loads its target from, when known:
/// a constant, or the exact value of its register at the site.
fn table_base(
    transfer: &Transfer,
    registers: Option<&[Option<u32>; 32]>,
) -> Option<Address<Image>> {
    match transfer.table {
        Some(TableBase::Address(address)) => Some(address),
        // The register's exact word is the table's address.
        Some(TableBase::Register(r)) => registers
            .and_then(|registers| registers[r as usize])
            .map(Address::new),
        None => None,
    }
}

/// The entries of the table a transfer loads its target from, when the
/// table is a sized object or a compiler jump table the relocations name.
fn table_entries(
    elf: &ImageFacts<'_>,
    transfer: &Transfer,
    registers: Option<&[Option<u32>; 32]>,
    control: &mut Work,
) -> Result<Option<Vec<u32>>> {
    let Some(address) = table_base(transfer, registers) else {
        return Ok(None);
    };
    match image::table(elf, address, control)? {
        Some(entries) => Ok(Some(entries)),
        None => image::jump_table(elf, address, control),
    }
}

/// The jump that follows a table's `entries` from `site` inside `function`:
/// its distinct non-null entries there, as code addresses in ascending
/// order.
fn table_jump(function: &Function, site: Address<Image>, entries: &[Address<Image>]) -> KnownJump {
    let inside = |target: Address<Image>| inside(function, target);
    // The analysis's jump record holds its addresses as the model's 64-bit
    // fields: a border.
    let mut targets: Vec<u64> = entries
        .iter()
        .filter(|&&entry| entry != Address::new(0))
        .map(|entry| Address::new(entry.get() & !1))
        .filter(|&target| inside(target))
        .map(|target| u64::from(target.get()))
        .collect();
    targets.sort_unstable();
    targets.dedup();
    KnownJump {
        site: u64::from(site.get()),
        targets,
    }
}

/// Whether `target` lies in `function`'s code.
fn inside(function: &Function, target: Address<Image>) -> bool {
    target
        .checked_sub(function.address)
        .is_some_and(|offset| offset < function.size)
}

/// Inspect one function with the same swept and common-engine table proofs
/// used by the stack analysis. The sink receives canonical machine facts;
/// names and source aggregate layouts do not select effects.
pub fn inspect_function(
    image: &ImageFacts<'_>,
    function: &Function,
    call_behavior: &dyn CallBehavior,
    options: oer_tools_analysis_riscv_analysis::ResearchOptions,
    control: &mut Work,
    sink: &mut dyn oer_tools_analysis_riscv_model::FunctionSink,
) -> Result<()> {
    inspect_function_as(
        image,
        function,
        call_behavior,
        options,
        &[],
        &oer_tools_analysis_riscv_lift::StructuralRiscvDecoder(crate::set::decoder(image)?),
        TrapSemantics::Unknown,
        control,
        sink,
    )
}

#[allow(clippy::too_many_arguments)]
fn inspect_function_as(
    image: &ImageFacts<'_>,
    function: &Function,
    call_behavior: &dyn CallBehavior,
    options: oer_tools_analysis_riscv_analysis::ResearchOptions,
    extra: &[KnownJump],
    decoder: &dyn oer_tools_analysis_riscv_model::FunctionSemantics,
    traps: TrapSemantics,
    control: &mut Work,
    sink: &mut dyn oer_tools_analysis_riscv_model::FunctionSink,
) -> Result<()> {
    use oer_tools_analysis_riscv_analysis::{
        FunctionInput, PreparedReferences, research_following_tables_with_options,
    };
    use oer_tools_analysis_riscv_model::NoSummaries;
    use oer_tools_analysis_riscv_program::ProgramView;
    let swept = sweep::transfers(image, function, control)?;
    let mut jumps = Vec::new();
    for jump in extra {
        control.checkpoint(1 + jump.targets.len() as u64)?;
        jumps.push(jump.clone());
    }
    for (site, entries) in &swept.jumps {
        jumps.push(table_jump(function, *site, entries));
    }
    let references = PreparedReferences::empty();
    let view = ProgramView::new(
        image.bytes(),
        image.file(),
        oer_tools_analysis_riscv_model::ConstantMemory::default(),
        control,
    )?
    .map_err(outside_profile)?;
    research_following_tables_with_options(
        FunctionInput {
            traps,
            image: Some(&view),
            section: function.section.get() as u32,
            extent: CodeRange {
                start: function.address.get().into(),
                length: u64::from(function.size.get()),
            },
            bytes: image::function_bytes(image.file(), function)?,
            relocations: &references,
            data_ranges: &[],
            jumps: &jumps,
            returns: &NoSummaries,
            call_behavior,
        },
        &DispatchTables {
            recognized: RecognizedTables {
                entries: &ReadOnlyTables { image },
                section: function.section.get() as u32,
            },
            known: &jumps,
        },
        decoder,
        control,
        sink,
        options,
    )?;
    Ok(())
}

/// The tables of a function's dispatches: the value analysis's `Dispatch`
/// records whose entries the image's facts prove ([`RecognizedTables`] over
/// [`ReadOnlyTables`]), but for the sites the sweep's own jumps already follow.
struct DispatchTables<'a> {
    recognized: RecognizedTables<'a>,
    known: &'a [KnownJump],
}

impl JumpTableSource for DispatchTables<'_> {
    type Table = JumpDispatch;

    fn same(&self, earlier: &JumpDispatch, later: &JumpDispatch) -> bool {
        self.recognized.same(earlier, later)
    }

    fn tables(
        &self,
        records: &[FunctionRecord],
        extent: CodeRange,
        control: &mut Work,
    ) -> Result<ProvenTables<JumpDispatch>> {
        let mut found = self.recognized.tables(records, extent, control)?;
        found
            .tables
            .retain(|table| !self.known.iter().any(|jump| jump.site == table.site()));
        Ok(found)
    }

    fn jump(&self, table: &JumpDispatch) -> KnownJump {
        self.recognized.jump(table)
    }
}

/// One function's facts: its sweep, then the value analysis over a graph
/// that follows the jump tables the sweep names, and those its `Dispatch`
/// records locate ([`DispatchTables`]). What it builds on the way is
/// admitted in `work`.
fn function_facts(
    elf: &ImageFacts<'_>,
    function: Function,
    sizes: &BTreeMap<Address<Image>, Offset>,
    observe: &mut image::Observe<'_>,
    control: &mut Work,
) -> Result<FunctionFacts> {
    control.checkpoint(u64::from(function.size.get()))?;
    let swept = sweep::transfers(elf, &function, control)?;
    let inside = |target: Address<Image>| inside(&function, target);
    let mut jumps: Vec<KnownJump> = Vec::new();
    for (site, entries) in &swept.jumps {
        let jump = table_jump(&function, *site, entries);
        jumps.push(jump);
    }
    let tables = DispatchTables {
        recognized: RecognizedTables {
            entries: &ReadOnlyTables { image: elf },
            section: function.section.get() as u32,
        },
        known: &jumps,
    };
    let mut observation = observe(&function, &jumps, &tables, control)?;
    if let Some(site) = observation.resolved_external_exit(&function) {
        let mut targets = Vec::new();
        for &(_, target, _) in observation.resolved.iter().filter(|(at, ..)| *at == site) {
            targets.push(u64::from(target.get()));
        }
        jumps.push(KnownJump {
            site: u64::from(site.get()),
            targets,
        });
        // Recheck the complete graph, including all stack writes. A resolved
        // tail target alone supplies neither a frame nor a callee bound.
        let tables = DispatchTables {
            recognized: RecognizedTables {
                entries: &ReadOnlyTables { image: elf },
                section: function.section.get() as u32,
            },
            known: &jumps,
        };
        observation = observe(&function, &jumps, &tables, control)?;
    }
    let mut transfers = swept.transfers;
    let mut table_bases = BTreeMap::new();
    let mut unresolved_registers = BTreeMap::new();
    for t in transfers.iter().filter(|t| t.target.is_none()) {
        let registers = observation.site_registers.get(&t.site);
        if let Some(base) = table_base(t, registers) {
            table_bases.insert(t.site, base);
        }
        if let Some(registers) = registers {
            unresolved_registers.insert(t.site, *registers);
        }
    }
    // The indirect sites before a table or the value analysis resolves them.
    let mut indirect = BTreeSet::new();
    for transfer in transfers.iter().filter(|t| t.target.is_none()) {
        indirect.insert(transfer.site);
    }
    let mut dispatched = Vec::new();
    // Sites whose table the link's relocations or a sized object name:
    // their entries replace whatever the value analysis read.
    let mut tabled = BTreeSet::new();
    for transfer in std::mem::take(&mut transfers) {
        let Some(entries) = table_entries(
            elf,
            &transfer,
            observation.site_registers.get(&transfer.site),
            control,
        )?
        else {
            dispatched.push(transfer);
            continue;
        };
        tabled.insert(transfer.site);
        let mut targets = Vec::new();
        // A Rust function pointer is never null: a zero entry is an empty
        // `Option<fn>` slot the code tests before calling.
        for &entry in &entries {
            // The table's word, its low bit cleared, is the target.
            let target = Address::new(entry & !1);
            if entry != 0 && (transfer.kind == TransferKind::Call || !inside(target)) {
                targets.push(target);
            }
        }
        targets.sort_unstable();
        targets.dedup();
        for target in targets {
            let transfer = Transfer {
                target: Some(target),
                source: None,
                table: None,
                load: None,
                ..transfer
            };
            dispatched.push(transfer);
        }
    }
    transfers = dispatched;
    // A jump whose every target the value analysis found inside the
    // function stays there: the sweep covers its code.
    transfers.retain(|t| t.target.is_some() || !observation.local_jumps.contains(&t.site));
    // The value analysis's targets of a site are a superset of its
    // runtime targets; a jump's targets inside the function are already
    // in the sweep.
    for (site, target, kind) in observation.resolved {
        if tabled.contains(&site) {
            continue;
        }
        transfers.retain(|t| !(t.site == site && t.target.is_none()));
        if kind == TransferKind::Tail && inside(target) {
            continue;
        }
        if !transfers
            .iter()
            .any(|t| t.site == site && t.target == Some(target))
        {
            let transfer = Transfer {
                site,
                target: Some(target),
                kind,
                source: None,
                table: None,
                load: None,
            };
            transfers.push(transfer);
        }
    }
    transfers.sort_by_key(|t| (t.site, t.target));
    let mut code_facts = BTreeMap::new();
    for transfer in transfers.iter().filter(|t| t.target.is_some()) {
        let fact = if tabled.contains(&transfer.site)
            || swept.tables.binary_search(&transfer.site).is_ok()
        {
            CodeFact::JumpTable
        } else if indirect.contains(&transfer.site) {
            CodeFact::ValueAnalysis
        } else {
            continue;
        };
        code_facts.insert(transfer.site, fact);
    }
    let mut call_arguments = BTreeMap::new();
    for t in &transfers {
        if t.kind == TransferKind::Call
            && t.target.is_some()
            && let Some(registers) = observation.site_registers.get(&t.site)
        {
            let arguments: [Option<u32>; 8] = core::array::from_fn(|i| registers[10 + i]);
            call_arguments.insert(t.site, arguments);
        }
    }
    let depth = observation.depth;
    let recorded = sizes.get(&function.address).copied();
    let (frame, source) = match (recorded, depth) {
        (Some(recorded), Some(depth)) if depth > recorded => {
            return Err(Error::new(
                ErrorCode::Integrity,
                format!(
                    "{}: observed sp depth {} exceeds its .stack_sizes {}",
                    function.label(),
                    depth.get(),
                    recorded.get()
                ),
            ));
        }
        // The record is the frame below a realigned `sp`; the realignment
        // may lower it by its slack beyond that, and every site after it
        // lies that much deeper, as the frame counts them.
        (Some(recorded), _) => (
            Some(recorded.checked_add(swept.realignment).ok_or_else(|| {
                Error::new(
                    ErrorCode::Integrity,
                    format!(
                        "{}: .stack_sizes {} and its realignment overflow",
                        function.label(),
                        recorded.get()
                    ),
                )
            })?),
            Some(FrameSource::StackSizes),
        ),
        (None, Some(depth)) if observation.complete => (Some(depth), Some(FrameSource::Observed)),
        (None, _) => (None, None),
    };
    let mut holes = Vec::new();
    for &site in &swept.undecoded {
        holes.push((site, Reason::Undecoded));
    }
    for &(site, needs) in &swept.outside_set {
        holes.push((site, Reason::OutsideSet { needs }));
    }
    let terminal_recursive_callees =
        recursion::terminal_callees(elf, &function, &transfers, &swept.jumps, control)?;
    let sites: Vec<Address<Image>> = swept
        .returns
        .iter()
        .filter(|&&(_, register)| register == Reg::T0.number())
        .map(|&(site, _)| site)
        .collect();
    let alternate_return = (!sites.is_empty()).then(|| AlternateReturn {
        sites,
        writes_t0: swept.writes_t0,
        exits: swept.returns.len()
            + transfers
                .iter()
                .filter(|transfer| transfer.kind == TransferKind::Tail)
                .count(),
    });
    Ok(FunctionFacts {
        function,
        frame,
        source,
        observed: depth,
        call_arguments,
        table_bases,
        jump_tables: swept.compiler_tables,
        unresolved_registers,
        complete: observation.complete,
        expression_limited: observation.expression_limited,
        limit_events: observation.limit_events,
        terminal_recursive_callees,
        transfers,
        code_facts,
        site_depths: observation.site_depths,
        level_drops: swept.level_drops,
        trap_state_writes: swept.trap_state_writes,
        float_sites: swept.float_sites,
        holes,
        alternate_links: swept.alternate_links,
        alternate_return,
        keeps_sp: observation.keeps_sp,
        edges: observation.edges,
    })
}

/// Rule 3 over the image: a function's jump through `t0` is a return only
/// where every entry into it links `t0` ([`sweep::alternate_return`]);
/// otherwise each such jump is a hole of the function, an indirect jump.
/// The entries are every transfer of the analysis into it, with the
/// register it links (`ra` or `t0` for a call, none for a tail transfer),
/// and every address of it the image makes or holds and the image's entry
/// point: an indirect transfer or the hardware enters there, neither known
/// to link `t0`.
fn alternate_returns(
    analysis: &mut Analysis,
    image: &ImageFacts<'_>,
    control: &mut Work,
) -> Result<()> {
    let mut links: BTreeMap<Address<Image>, Vec<u8>> = analysis
        .functions
        .iter()
        .filter(|(_, facts)| facts.alternate_return.is_some())
        .map(|(&entry, _)| (entry, Vec::new()))
        .collect();
    if links.is_empty() {
        return Ok(());
    }
    for facts in analysis.functions.values() {
        control.checkpoint(1)?;
        for transfer in &facts.transfers {
            let Some(entry) = transfer.target.and_then(|target| links.get_mut(&target)) else {
                continue;
            };
            entry.push(match transfer.kind {
                TransferKind::Call
                    if facts.alternate_links.binary_search(&transfer.site).is_ok() =>
                {
                    Reg::T0.number()
                }
                TransferKind::Call => Reg::RA.number(),
                TransferKind::Tail => Reg::ZERO.number(),
            });
        }
    }
    let unknown = Reg::ZERO.number();
    for address_use in image.address_uses() {
        control.checkpoint(1)?;
        if let Some(entry) =
            relocations::taken_address(address_use).and_then(|address| links.get_mut(&address))
        {
            entry.push(unknown);
        }
    }
    if let Some(entry) = Address::of_field("ELF entry", image.file().entry())
        .ok()
        .and_then(|address| links.get_mut(&address))
    {
        entry.push(unknown);
    }
    for (address, links) in links {
        let Some(facts) = analysis.functions.get_mut(&address) else {
            continue;
        };
        let Some(alternate) = &facts.alternate_return else {
            continue;
        };
        if !sweep::alternate_return(links, alternate.writes_t0, alternate.exits) {
            let sites = alternate.sites.clone();
            facts
                .holes
                .extend(sites.into_iter().map(|site| (site, Reason::IndirectJump)));
        }
    }
    Ok(())
}

impl Analysis {
    /// Number of distinct functions that reached their expression capacity.
    pub fn expression_limited_functions(&self) -> usize {
        self.functions
            .values()
            .filter(|facts| facts.expression_limited)
            .count()
    }

    /// The worst-case bound of the function at `root`.
    pub fn bound(&self, root: Address<Image>) -> Result<Bound> {
        self.bound_with(root, &Resolutions::new())
    }

    /// [`Self::bound`] with `resolutions` for the indirect sites the
    /// analysis left unresolved: such a site reaches each of its targets.
    pub fn bound_with(&self, root: Address<Image>, resolutions: &Resolutions) -> Result<Bound> {
        self.bound_cut(root, resolutions, None)
    }

    /// Reachability under the same rules as [`Bound::reached`], without
    /// following transfers at `cut` sites. Their owning functions remain
    /// reached. An empty cut gives exactly [`Self::bound_with`]'s inventory.
    pub fn reached_cut(
        &self,
        root: Address<Image>,
        resolutions: &Resolutions,
        cut: &BTreeSet<Address<Image>>,
    ) -> Result<BTreeSet<Address<Image>>> {
        Ok(self.bound_cut(root, resolutions, Some(cut))?.reached)
    }

    fn bound_cut(
        &self,
        root: Address<Image>,
        resolutions: &Resolutions,
        cut: Option<&BTreeSet<Address<Image>>>,
    ) -> Result<Bound> {
        if !self.functions.contains_key(&root) {
            return Err(Error::new(
                ErrorCode::NotFound,
                format!("{root:#010x} is not a function start"),
            ));
        }
        let mut walk = Walk {
            analysis: self,
            resolutions,
            cut,
            memo: BTreeMap::new(),
            stack: Vec::new(),
            // A refusal of every bound.
            unresolved: resolutions
                .refused_bounds()
                .iter()
                .map(|refused| (refused.at, refused.reason))
                .collect(),
            assumptions: BTreeSet::new(),
            sites: BTreeMap::new(),
            root,
            predecessors: BTreeMap::new(),
        };
        let (mut bytes, path) = walk.visit(root)?;
        // A trap entry the image installs may be taken on top of any point
        // of the root's stack: its depth joins the bound, its holes too.
        for &entry in resolutions.installed_entries() {
            if !self.functions.contains_key(&entry) {
                return Err(Error::new(
                    ErrorCode::NotFound,
                    format!("the installed trap entry {entry:#010x} is not a function start"),
                ));
            }
            // Its own trap return ends its trap, not a handler's work it
            // joins: no level drop of the bounds it joins, where it writes
            // neither the state that return restores the level from nor the
            // threshold.
            // The entry and every function its walk visits.
            let own = self.bound_cut(entry, &resolutions.without_installed_entries(), None)?;
            for function in &own.reached {
                if let Some(&(site, csr)) = self.functions[function].trap_state_writes.first() {
                    return Err(Error::new(
                        ErrorCode::Integrity,
                        format!(
                            "the installed trap entry {} reaches {}, which writes CSR {csr:#05x} \
                             at {site:#010x}",
                            self.functions[&entry].function.label(),
                            self.functions[function].function.label()
                        ),
                    ));
                }
            }
            let (depth, _) = walk.visit(entry)?;
            bytes = bytes.checked_add(depth).ok_or_else(|| {
                Error::new(
                    ErrorCode::Integrity,
                    "a bound and an installed entry overflow",
                )
            })?;
        }
        // An unfolded recursive function has both ordinary and terminal
        // memo entries; code checks need each reached function only once.
        let reached: BTreeSet<_> = walk.memo.keys().map(|(address, _)| *address).collect();
        let installed = resolutions.installed_entries();
        let level_drops = reached
            .iter()
            .flat_map(|function| {
                let own = installed.contains(function);
                self.functions[function]
                    .level_drops
                    .iter()
                    .copied()
                    .filter(move |&(_, drop)| !(own && drop == LevelDrop::Return))
            })
            .collect();
        Ok(Bound {
            root,
            bytes: walk.unresolved.is_empty().then_some(bytes),
            partial: bytes,
            unresolved: walk.unresolved.into_iter().collect(),
            path,
            level_drops,
            assumptions: walk.assumptions,
            sites: walk.sites,
            reached,
            predecessors: std::sync::Arc::new(walk.predecessors),
        })
    }

    /// The exact values argument register `a{register}` holds at every
    /// direct call of `callee`, or the first call site where it is not
    /// exact. Complete only for a callee whose address nothing takes
    /// ([`taken_addresses`]): every call of it is then a direct one.
    pub fn constant_arguments(
        &self,
        callee: Address<Image>,
        register: usize,
    ) -> Result<BTreeSet<u32>> {
        let mut values = BTreeSet::new();
        for facts in self.functions.values() {
            for transfer in &facts.transfers {
                if transfer.kind != TransferKind::Call || transfer.target != Some(callee) {
                    continue;
                }
                let value = facts
                    .call_arguments
                    .get(&transfer.site)
                    .and_then(|arguments| arguments.get(register).copied().flatten())
                    .ok_or_else(|| {
                        Error::new(
                            ErrorCode::Unavailable,
                            format!(
                                "a{register} at the call of {callee:#010x} at {:#010x} is not exact",
                                transfer.site
                            ),
                        )
                    })?;
                values.insert(value);
            }
        }
        Ok(values)
    }

    /// Whether the psABI's preserved-register contract holds across
    /// `transfer` of `facts`: it links `ra`, or links `t0` to a callee that
    /// keeps `sp`.
    pub(crate) fn preserves(&self, facts: &FunctionFacts, transfer: &Transfer) -> bool {
        facts.alternate_links.binary_search(&transfer.site).is_err()
            || transfer
                .target
                .and_then(|target| self.functions.get(&target))
                .is_some_and(|callee| callee.keeps_sp)
    }

    /// Whether `address` lies inside a function's extent.
    fn in_function(&self, address: Address<Image>) -> bool {
        self.functions
            .range(..=address)
            .next_back()
            .is_some_and(|(&start, facts)| {
                address
                    .checked_sub(start)
                    .is_some_and(|offset| offset < facts.function.size)
            })
    }

    fn in_code(&self, address: Address<Image>) -> bool {
        self.code
            .iter()
            .any(|&(start, end)| address >= start && address < end)
    }
}

type DepthPath = (Offset, Vec<(Address<Image>, Offset)>);

struct Walk<'a> {
    analysis: &'a Analysis,
    resolutions: &'a Resolutions,
    cut: Option<&'a BTreeSet<Address<Image>>>,
    // A terminal recursive callee still has its full frame and nonrecursive
    // callees, but its direct self-edges are infeasible. Never reuse that
    // summary for an ordinary invocation of the same address.
    memo: BTreeMap<(Address<Image>, bool), DepthPath>,
    stack: Vec<(Address<Image>, bool)>,
    unresolved: BTreeSet<(Place, Reason)>,
    assumptions: BTreeSet<Assumption>,
    sites: BTreeMap<Address<Image>, TakenSite>,
    root: Address<Image>,
    predecessors: BTreeMap<Address<Image>, Predecessor>,
}

impl Walk<'_> {
    /// The deepest bytes below `address`'s entry `sp` over what is resolved,
    /// with its path. Unknown frames count as zero; they are reported.
    fn visit(&mut self, address: Address<Image>) -> Result<DepthPath> {
        self.visit_context(address, false)
    }

    fn visit_context(&mut self, address: Address<Image>, terminal: bool) -> Result<DepthPath> {
        let key = (address, terminal);
        // Only the deliberately unfolded direct self-call may reenter the
        // same address. An indirect or mutual cycle remains unresolved.
        if self.stack.iter().any(|&(at, _)| at == address)
            && !(terminal && self.stack.last() == Some(&(address, false)))
        {
            self.unresolved
                .insert((Place::Function(address), Reason::Recursion));
            return Ok((Offset::new(0), Vec::new()));
        }
        if let Some(known) = self.memo.get(&key) {
            return Ok(known.clone());
        }
        let facts = &self.analysis.functions[&address];
        self.unresolved.extend(
            self.resolutions
                .refused_function(address)
                .iter()
                .map(|refused| (refused.at, refused.reason)),
        );
        let frame = facts.frame.unwrap_or_else(|| {
            self.unresolved
                .insert((Place::Function(address), Reason::Unframed));
            Offset::new(0)
        });
        self.unresolved.extend(
            facts
                .holes
                .iter()
                .map(|&(site, reason)| (Place::Site(site), reason)),
        );
        self.stack.push(key);
        // The deepest point of this function alone is its frame.
        let mut deepest = (frame, Vec::new());
        for transfer in &facts.transfers {
            if self.cut.is_some_and(|cut| cut.contains(&transfer.site)) {
                continue;
            }
            let direct_self = transfer.kind == TransferKind::Call
                && transfer.target == Some(address)
                && facts.terminal_recursive_callees;
            if terminal && direct_self {
                continue;
            }
            if !self.analysis.preserves(facts, transfer) {
                self.unresolved
                    .insert((Place::Site(transfer.site), Reason::UnpreservedCall));
                continue;
            }
            // A site the machine code leaves unresolved takes its targets
            // from facts: a refusal of the image's facts is a hole of it, and
            // a fact that answers for itself refuses it whatever another
            // fact gives it.
            if transfer.target.is_none() {
                let image = self.resolutions.refused_facts();
                self.unresolved
                    .extend(image.iter().map(|refused| (refused.at, refused.reason)));
                if let Some(refused) = self.resolutions.refused_site(transfer.site) {
                    self.unresolved.insert((refused.at, refused.reason));
                    continue;
                }
                if !image.is_empty() {
                    continue;
                }
            }
            let targets: Vec<Address<Image>> =
                match (transfer.target, self.resolutions.get(transfer.site)) {
                    (Some(target), _) => {
                        if let Some(&fact) = facts.code_facts.get(&transfer.site)
                            && !self.sites.contains_key(&transfer.site)
                        {
                            let targets = facts
                                .transfers
                                .iter()
                                .filter(|t| t.site == transfer.site)
                                .count();
                            let site = TakenSite {
                                targets,
                                source: SiteSource::Code(fact),
                            };
                            self.sites.insert(transfer.site, site);
                        }
                        vec![target]
                    }
                    (None, Some(resolved)) if resolved.resolves() => {
                        self.assumptions
                            .extend(resolved.facts.iter().filter_map(|fact| fact.assumption()));
                        self.sites
                            .entry(transfer.site)
                            .or_insert_with(|| TakenSite {
                                targets: resolved.targets.len(),
                                source: SiteSource::Facts(resolved.facts.clone()),
                            });
                        resolved.targets.iter().copied().collect()
                    }
                    (None, Some(_)) => {
                        self.unresolved
                            .insert((Place::Site(transfer.site), Reason::NoCandidate));
                        continue;
                    }
                    (None, None) => {
                        let reason = match (transfer.kind, transfer.source) {
                            (TransferKind::Tail, _) => Reason::IndirectJump,
                            (TransferKind::Call, Some(TargetSource::StackSlot)) => {
                                Reason::StackSlotCall
                            }
                            (TransferKind::Call, Some(TargetSource::Memory)) => Reason::LoadedCall,
                            (TransferKind::Call, _) => Reason::RegisterCall,
                        };
                        self.unresolved.insert((Place::Site(transfer.site), reason));
                        continue;
                    }
                };
            let at = facts
                .site_depths
                .get(&transfer.site)
                .copied()
                .unwrap_or(frame);
            for target in targets {
                if self.resolutions.is_exit(target) {
                    // The path ends here; the site's own depth counts.
                    if at > deepest.0 {
                        deepest = (at, Vec::new());
                    }
                    continue;
                }
                if !self.analysis.functions.contains_key(&target) {
                    let reason = if self.analysis.in_function(target) {
                        Reason::IntoFunction
                    } else if self.analysis.in_code(target) {
                        Reason::OutsideFunctions
                    } else {
                        Reason::OutsideImage
                    };
                    self.unresolved.insert((Place::Site(transfer.site), reason));
                    continue;
                }
                if target != self.root && !self.predecessors.contains_key(&target) {
                    self.predecessors.insert(
                        target,
                        Predecessor {
                            caller: address,
                            site: transfer.site,
                        },
                    );
                }
                let below = if direct_self {
                    self.visit_context(target, true)
                } else {
                    self.visit(target)
                }?;
                let depth = at.checked_add(below.0).ok_or_else(|| {
                    Error::new(
                        ErrorCode::Integrity,
                        format!(
                            "the depth below {} passes 32 bits at {:#010x}",
                            facts.function.label(),
                            transfer.site
                        ),
                    )
                })?;
                if depth > deepest.0 {
                    deepest = (depth, below.1);
                }
            }
        }
        self.stack.pop();
        let mut path = vec![(address, frame)];
        path.extend(deepest.1);
        let result = (deepest.0, path);
        self.memo.insert(key, result.clone());
        Ok(result)
    }
}

#[cfg(test)]
mod tests;

/// Work whose limit is already passed: every checkpoint refuses.
#[cfg(test)]
fn exhausted() -> Work {
    let mut work = Work::new(0);
    work.checkpoint(1).expect_err("the limit is passed");
    work
}
