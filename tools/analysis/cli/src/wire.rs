//! JSON documents printed by the `blobray` CLI with `--format json`.
//!
//! The renderer emits these shapes and typed clients decode them; payloads are
//! the application/domain records themselves, not copies of their schemas.
use oer_tools_analysis_blobray_domain::{
    FunctionBlock, LibraryFunction, RegisterAccess, RegisterAccessSummary,
};
use oer_tools_analysis_riscv_model::{
    ArtifactId, CallAbi, FunctionCoverage, FunctionRecord, ReadOnlyWindow, SemanticSummary,
};
use serde::{Deserialize, Serialize};

/// Schema of the `register-accesses` document
/// (`{"schema":14,"inputs":[...],"abi":...,"call_summaries":...,"read_only":[...],"records":[...],"groups":[...],"summary":{...}}`;
/// `groups` only with `--group-by`, `call_results` only for selected result sources).
pub const REGISTER_ACCESSES_SCHEMA: u32 = 14;

/// One analyzed input of a `register-accesses` document, by position.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterAccessInput {
    pub role: String,
    pub sha256: ArtifactId,
}

/// Every register access of the analyzed inputs; see `REGISTER_ACCESSES_SCHEMA`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterAccessDocument {
    pub schema: u32,
    pub analysis_resources: oer_tools_analysis_riscv_model::AnalysisResources,
    /// Selected callee names; absent for the load-only query.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub call_results: Vec<String>,
    /// Opt-in provenance through symbolic pointers; absent in ordinary reports.
    #[serde(default, skip_serializing_if = "is_false")]
    pub symbolic_stores: bool,
    /// The names an `--analyze-named` analysis was restricted to; absent for
    /// the analysis of every function.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub analyzed_functions: Vec<String>,
    pub inputs: Vec<RegisterAccessInput>,
    /// The calling convention the analysis assumed, if any.
    pub abi: Option<CallAbi>,
    /// Whether calls used callee summaries for constants and bit dependencies.
    pub call_summaries: bool,
    /// Whether the analysis followed pointers loaded from named or constant
    /// words (`--pointer-chains`); absent without it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub pointer_chains: bool,
    /// The windows the analysis took as read-only.
    pub read_only: Vec<ReadOnlyWindow>,
    /// The records the request's filter selected: its observations, every
    /// blocked function it names and every gap.
    pub records: Vec<RegisterAccess>,
    /// The selected observations grouped as `--group-by` requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groups: Option<Vec<oer_tools_analysis_blobray_application::access_groups::AccessGroup>>,
    /// The whole analysis, independent of the filter.
    pub summary: RegisterAccessSummary,
}

fn is_false(value: &bool) -> bool {
    !value
}

/// Schema of the `function-records` document
/// (`{"schema":14,"inputs":[...],"abi":...,"call_summaries":...,"read_only":[...],"functions":[...]}`).
/// A name no input defines is refused before the analysis.
pub const FUNCTION_RECORDS_SCHEMA: u32 = 14;
pub const FIELD_ACCESSES_SCHEMA: u32 = 7;
pub const CALLERS_SCHEMA: u32 = 7;

/// Every memory access of the analyzed functions that lands on one field
/// offset, as a field of its root ([`oer_tools_analysis_blobray_application::field`]), and the functions no
/// analysis could read.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldAccessesDocument {
    pub schema: u32,
    pub analysis_resources: oer_tools_analysis_riscv_model::AnalysisResources,
    pub inputs: Vec<RegisterAccessInput>,
    /// The calling convention the analysis assumed, if any.
    pub abi: Option<CallAbi>,
    /// Whether calls used callee summaries for constants and bit dependencies.
    pub call_summaries: bool,
    /// Whether the analysis followed pointers loaded from named or constant
    /// words (`--pointer-chains`); absent without it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub pointer_chains: bool,
    /// The windows the analysis took as read-only.
    pub read_only: Vec<ReadOnlyWindow>,
    /// The field's displacement from the last loaded pointer or the root.
    pub offset: i64,
    /// The access width the request selects, if any.
    pub width: Option<u8>,
    /// The functions with at least one such access, in input, object and
    /// symbol order.
    pub functions: Vec<oer_tools_analysis_blobray_application::field::FieldAccessFunction>,
    /// Functions that cannot be analyzed: their accesses are unknown.
    pub blocked: Vec<LibraryFunction>,
    /// Analyzed functions whose coverage or value semantics is incomplete:
    /// some of their accesses may be missing above.
    pub partial: u64,
    /// `partial` by cause.
    pub partial_causes: oer_tools_analysis_blobray_domain::PartialCauses,
    /// Code no function covers, whose accesses are unknown too.
    pub gaps: u64,
    /// Accesses of the analyzed functions whose address is not known at
    /// all, so no field selection sees them.
    pub unknown_addresses: u64,
}

/// The complete analysis of every function the request names, in input,
/// object and symbol order.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FunctionRecordsDocument {
    pub schema: u32,
    pub analysis_resources: oer_tools_analysis_riscv_model::AnalysisResources,
    pub inputs: Vec<RegisterAccessInput>,
    /// The calling convention the analysis assumed, if any.
    pub abi: Option<CallAbi>,
    /// Whether calls used callee summaries for constants and bit dependencies.
    pub call_summaries: bool,
    /// Whether the analysis followed pointers loaded from named or constant
    /// words (`--pointer-chains`); absent without it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub pointer_chains: bool,
    /// The windows the analysis took as read-only.
    pub read_only: Vec<ReadOnlyWindow>,
    pub functions: Vec<NamedFunction>,
}

/// One function a `function-records` request names.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum NamedFunction {
    /// Its records: every fact, expression and value the analysis derived.
    Analyzed {
        function: LibraryFunction,
        /// Coverage and value semantics are both complete.
        complete: bool,
        coverage: FunctionCoverage,
        semantics: SemanticSummary,
        records: Vec<FunctionRecord>,
        /// Ordered tables or complete target sets proven by the build's facts.
        /// Each payload explicitly distinguishes index mappings from sets.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        jump_tables: Vec<oer_tools_analysis_riscv_model::JumpDispatch>,
    },
    /// It cannot be analyzed; its behavior is unknown.
    Blocked {
        function: LibraryFunction,
        reason: FunctionBlock,
    },
}

/// Call/branch references and candidate pointer storage for requested symbols.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallersDocument {
    pub schema: u32,
    pub analysis_resources: oer_tools_analysis_riscv_model::AnalysisResources,
    pub inputs: Vec<RegisterAccessInput>,
    /// The calling convention the analysis assumed, if any.
    pub abi: Option<CallAbi>,
    /// Whether calls used callee summaries for constants and bit dependencies.
    pub call_summaries: bool,
    /// Whether the analysis followed pointers loaded from named or constant
    /// words (`--pointer-chains`); absent without it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub pointer_chains: bool,
    /// The windows the analysis took as read-only.
    pub read_only: Vec<ReadOnlyWindow>,
    /// The requested symbol names.
    pub symbols: Vec<String>,
    /// The referencing functions, in input, object and symbol order.
    pub callers: Vec<oer_tools_analysis_blobray_application::references::Caller>,
    /// Candidates for indirect calls, not proven calls.
    pub stored: Vec<oer_tools_analysis_blobray_application::references::Stored>,
    pub scan: oer_tools_analysis_blobray_application::references::ScanSummary,
    pub functions: u64,
    pub partial: u64,
    pub partial_causes: oer_tools_analysis_blobray_domain::PartialCauses,
    /// Functions that cannot be analyzed: their references are unknown.
    pub blocked: Vec<LibraryFunction>,
    /// Code no function covers.
    pub gaps: u64,
}

/// Schema of the `call-arguments` document
/// (`{"schema":8,"inputs":[...],"abi":...,"call_summaries":...,"read_only":[...],"symbols":[...],"callers":[...],"blocked":[...],"partial":N,"partial_causes":{...},"gaps":N}`).
/// Schema 8: an unknown argument names its cause (`UnknownCause`).
pub const CALL_ARGUMENTS_SCHEMA: u32 = 8;

/// The argument registers at every call site of the named functions.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallArgumentsDocument {
    pub schema: u32,
    pub analysis_resources: oer_tools_analysis_riscv_model::AnalysisResources,
    pub inputs: Vec<RegisterAccessInput>,
    /// The calling convention the analysis assumed, if any.
    pub abi: Option<CallAbi>,
    /// Whether calls used callee summaries for constants and bit dependencies.
    pub call_summaries: bool,
    /// Whether the analysis followed pointers loaded from named or constant
    /// words (`--pointer-chains`); absent without it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub pointer_chains: bool,
    /// The windows the analysis took as read-only.
    pub read_only: Vec<ReadOnlyWindow>,
    /// The requested function names.
    pub symbols: Vec<String>,
    /// The calling functions with their call sites, in input, object and
    /// symbol order.
    pub callers: Vec<oer_tools_analysis_blobray_application::call_arguments::CallingFunction>,
    /// Functions that cannot be analyzed: their calls are unknown.
    pub blocked: Vec<LibraryFunction>,
    /// Analyzed functions whose coverage or value semantics are incomplete:
    /// they can hold further call sites or less precise values.
    pub partial: u64,
    /// `partial` by cause.
    pub partial_causes: oer_tools_analysis_blobray_domain::PartialCauses,
    /// Code no function covers.
    pub gaps: u64,
}

/// Schema of the `parameter-origins` document
/// (`{"schema":2,"inputs":[...],"abi":...,"call_summaries":...,"read_only":[...],"symbol":...,"parameter":N,"origins":[...],"shared":[...],"stores":[...]?,"blocked":[...],"partial":N,"partial_causes":{...},"gaps":N,"scan":{...}}`).
/// Schema 2: the names the walk joined that several functions define
/// (`shared`), and the parameter's stores (`stores`, with `--stores`).
pub const PARAMETER_ORIGINS_SCHEMA: u32 = 4;

/// Every origin of one parameter of one function.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParameterOriginsDocument {
    pub schema: u32,
    pub analysis_resources: oer_tools_analysis_riscv_model::AnalysisResources,
    pub inputs: Vec<RegisterAccessInput>,
    /// The calling convention the analysis assumed, if any.
    pub abi: Option<CallAbi>,
    /// Whether calls used callee summaries for constants and bit dependencies.
    pub call_summaries: bool,
    /// Whether the analysis followed pointers loaded from named or constant
    /// words (`--pointer-chains`); absent without it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub pointer_chains: bool,
    /// The windows the analysis took as read-only.
    pub read_only: Vec<ReadOnlyWindow>,
    /// The caller's declarations (`--constant-word`, `--constant-bytes`),
    /// by index, each with its source, the stores seen that agree with it,
    /// and the stores of the whole word whose value the analysis does not
    /// know (`unchecked`, with the value as the analysis holds it). A
    /// declaration is the caller's claim: it rests on those unchecked
    /// stores and on every store the analysis did not see; one a store
    /// contradicts refuses the run.
    pub declarations: Vec<oer_tools_analysis_blobray_application::declarations::Checked>,
    /// The function whose parameter is followed.
    pub symbol: String,
    /// The parameter, as its argument register `a<parameter>`.
    pub parameter: u8,
    /// Every origin: a value with its chain of sites, or the site and cause
    /// that stopped a chain.
    pub origins: Vec<oer_tools_analysis_blobray_application::parameter_origins::Origin>,
    /// Every name the walk joined that more than one function defines: the
    /// walk took them as one function.
    pub shared: Vec<oer_tools_analysis_blobray_application::parameter_origins::SharedName>,
    /// With `--stores`: every store of the parameter in the bodies of the
    /// functions the symbol names, with its address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stores: Option<Vec<oer_tools_analysis_blobray_application::parameter_origins::Store>>,
    /// Functions that cannot be analyzed: their calls are unknown, so they
    /// can hold further sites.
    pub blocked: Vec<LibraryFunction>,
    /// Analyzed functions whose coverage or value semantics are incomplete.
    pub partial: u64,
    /// `partial` by cause.
    pub partial_causes: oer_tools_analysis_blobray_domain::PartialCauses,
    /// Code no function covers.
    pub gaps: u64,
    /// The scan of data words for taken addresses.
    pub scan: oer_tools_analysis_blobray_application::references::ScanSummary,
}

/// Schema of the `mmio-diff` document.
pub const MMIO_DIFF_SCHEMA: u32 = 8;

/// The MMIO difference of two builds.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MmioDiffDocument {
    pub schema: u32,
    pub analysis_resources: oer_tools_analysis_riscv_model::AnalysisResources,
    pub old: Vec<RegisterAccessInput>,
    pub new: Vec<RegisterAccessInput>,
    pub abi: Option<CallAbi>,
    /// Whether calls used callee summaries for constants and bit dependencies.
    pub call_summaries: bool,
    /// Whether the analysis followed pointers loaded from named or constant
    /// words (`--pointer-chains`); absent without it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub pointer_chains: bool,
    /// The windows the analysis took as read-only.
    pub read_only: Vec<ReadOnlyWindow>,
    #[serde(flatten)]
    pub diff: oer_tools_analysis_blobray_domain::MmioDiff,
}

/// Schema of the `symbols` document (`{"schema":2,"inputs":[...],"symbols":[...]}`).
pub const SYMBOLS_SCHEMA: u32 = 2;

/// The set each file of the inputs is read by, and its encodings outside
/// it.
#[derive(Clone, Debug, Serialize)]
pub struct InstructionSetsDocument {
    pub analysis_resources: oer_tools_analysis_riscv_model::AnalysisResources,
    pub inputs: Vec<RegisterAccessInput>,
    pub sets: Vec<oer_tools_analysis_blobray_application::instruction_sets::InputSets>,
}

/// The defined function and data symbols of the inputs.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SymbolsDocument {
    pub schema: u32,
    pub analysis_resources: oer_tools_analysis_riscv_model::AnalysisResources,
    pub inputs: Vec<RegisterAccessInput>,
    pub symbols: Vec<oer_tools_analysis_blobray_application::symbols::SymbolRow>,
}

/// Schema of the `strings` document (`{"schema":2,"inputs":[...],"strings":[...]}`).
pub const STRINGS_SCHEMA: u32 = 2;

/// The NUL-terminated text of the inputs' read-only data sections.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StringsDocument {
    pub schema: u32,
    pub analysis_resources: oer_tools_analysis_riscv_model::AnalysisResources,
    pub inputs: Vec<RegisterAccessInput>,
    pub strings: Vec<oer_tools_analysis_blobray_application::symbols::StringRow>,
}
