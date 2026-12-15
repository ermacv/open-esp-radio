use clap::{Parser, Subcommand, ValueEnum};
use oer_tools_analysis_blobray_application as app;
use oer_tools_analysis_riscv_model::{
    AnalysisLimited, AnalysisResources, AnalysisUsage, CallAbi, Declaration, DeclarationIndex,
    Declared, Error, ErrorCode, LimitReason, OperationLimits, ReadOnlyWindow, Result, Work,
};
use std::io::Write;
use std::{
    ffi::{OsStr, OsString},
    path::PathBuf,
    process::ExitCode,
};
mod command_tree;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Default, ValueEnum)]
enum Format {
    #[default]
    Human,
    Json,
}

/// The calling convention a library analysis may assume.
#[derive(Clone, Copy, ValueEnum)]
enum AbiArg {
    /// The RISC-V integer calling convention: a call keeps sp, gp, tp and
    /// s0-s11.
    RiscvInteger,
}

/// Explicit assumptions of a library analysis; none by default.
#[derive(clap::Args)]
struct Assumptions {
    /// Assume this calling convention at every call the analysis cannot
    /// follow; without it, every register is unknown after such a call and
    /// an access through a preserved register loses its address.
    #[arg(long, value_enum)]
    abi: Option<AbiArg>,
    /// Compute shared result/argument summaries in two analyses, in
    /// callee-first order; result constants propagate through acyclic calls.
    #[arg(long)]
    call_summaries: bool,
    /// Apply public-header ABI contracts through call summaries.
    #[arg(long, requires = "call_summaries", value_name = "FILE", value_parser = parse_signatures)]
    signatures: Option<app::signatures::Signatures>,
    /// START:LENGTH range read-only at run time whatever a linked image's
    /// section flags say, such as flash mapped for reading: constants are
    /// read from it. Take it from the chip's memory map; repeat for more.
    #[arg(long = "read-only", value_name = "START:LENGTH", value_parser = parse_window)]
    read_only: Vec<ReadOnlyWindow>,
    /// Follow pointers loaded from named or constant words: a load through a
    /// relocation keeps its symbolic value, and an access through a pointer
    /// loaded from an absolute address gets a root and a path. More values
    /// stay symbolic, so the analysis takes more memory and work.
    #[arg(long)]
    pointer_chains: bool,
    /// Read the files of the input ROLE that declare no architecture
    /// (`Tag_RISCV_arch`) as this ISA string declares (`rv32imc`); a file
    /// that declares one, each archive member apart, is read by its own.
    /// Repeat for other inputs; a file of an input without it that
    /// declares none is refused.
    #[arg(long = "isa", value_name = "ROLE=ISA", value_parser = parse_role_isa)]
    isa: Vec<RoleIsa>,
}

impl Assumptions {
    /// The application's assumptions.
    ///
    /// # Errors
    ///
    /// None today: the signature is the callers' one.
    fn analysis(&self) -> Result<app::library::Assumptions<'_>> {
        Ok(app::library::Assumptions {
            functions: &[],
            symbolic_stores: false,
            pointer_chains: self.pointer_chains,
            abi: self.abi.map(|AbiArg::RiscvInteger| CallAbi::RiscvInteger),
            call_summaries: self.call_summaries,
            signatures: self.signatures.as_ref(),
            call_results: &[],
            read_only: &self.read_only,
            declarations: &[],
        })
    }
}

fn parse_signatures(path: &str) -> Result<app::signatures::Signatures> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| Error::new(ErrorCode::Io, format!("{path}: {e}")))?;
    app::signatures::Signatures::parse(&text)
}

#[derive(Parser)]
#[command(
    name = "blobray",
    about = "Captured binary research inside this process: library register accesses and function records"
)]
struct Cli<B: Binding> {
    #[arg(long, global = true, value_enum, default_value = "human")]
    format: Format,
    #[command(subcommand)]
    command: Command<B>,
}

#[derive(Subcommand)]
enum Command<B: Binding> {
    /// Analyze every function of captured libraries in this process and report
    /// the memory addresses they access, with blocked functions and gaps.
    RegisterAccesses {
        /// Repeat; a function names its input by position.
        #[arg(long = "input", required = true, value_name = "ROLE=PATH", value_parser = BindingParser::<B>::new())]
        inputs: Vec<B>,
        /// START:LENGTH candidate interval; without one, every numeric address.
        #[arg(long = "range", value_parser = parse_range)]
        ranges: Vec<oer_tools_analysis_blobray_domain::ImageRegion>,
        /// Track result bits of calls to these names (repeat, or give several names).
        #[arg(long, num_args = 1.., value_name = "NAME")]
        call_results: Vec<String>,
        /// Include stored-bit provenance through symbolic pointers.
        #[arg(long)]
        symbolic_stores: bool,
        /// Keep only observations in this 32-bit word; repeat for several.
        /// Blocked functions, gaps and the summary are never filtered.
        #[arg(long = "address", value_parser = parse_number, value_name = "ADDRESS")]
        addresses: Vec<u64>,
        /// Keep only observations of this function; repeat for several.
        #[arg(long = "function", value_name = "NAME")]
        functions: Vec<String>,
        /// Analyze only the functions `--function` names, every definition of
        /// each name in every input, instead of every function. With
        /// `--call-summaries` their transitive callees are analyzed too, for
        /// their summaries only; without it, every call is one the analysis
        /// cannot follow, as in the whole analysis. No caller of a named
        /// function is analyzed, and the summary counts the named functions
        /// alone (gaps stay whole). The answer is this analysis', not a
        /// filter of the whole one.
        #[arg(long, requires = "functions")]
        analyze_named: bool,
        /// Group the selected observations by word or by function. The human
        /// format groups by address when a filter is given without it.
        #[arg(long = "group-by", value_enum)]
        group_by: Option<GroupKey>,
        #[command(flatten)]
        assumptions: Assumptions,
        #[command(flatten)]
        limits: InProcessOptions,
    },
    /// Analyze the named functions of captured libraries in this process (with
    /// `--call-summaries`, also their transitive callees, for their summaries)
    /// and report their complete records: every fact, expression and value the
    /// analysis derived, with coverage and semantics completeness.
    FunctionRecords {
        /// Repeat; a function names its input by position.
        #[arg(long = "input", required = true, value_name = "ROLE=PATH", value_parser = BindingParser::<B>::new())]
        inputs: Vec<B>,
        /// A function symbol name to report; repeat for several.
        #[arg(long = "function", required = true, value_name = "NAME")]
        functions: Vec<String>,
        #[command(flatten)]
        assumptions: Assumptions,
        #[command(flatten)]
        limits: InProcessOptions,
    },
    /// Analyze every function of captured libraries in this process and report
    /// every memory access that lands on one field offset, as a root symbol,
    /// register or stack and the path of loaded pointers to the field.
    FieldAccesses {
        /// Repeat; a function names its input by position.
        #[arg(long = "input", required = true, value_name = "ROLE=PATH", value_parser = BindingParser::<B>::new())]
        inputs: Vec<B>,
        /// The field's byte displacement from its pointer or root.
        #[arg(long, allow_negative_numbers = true, value_parser = parse_displacement)]
        offset: oer_tools_analysis_address::Displacement,
        /// Only accesses of this many bytes: 1, 2 or 4.
        #[arg(long, value_parser = parse_width)]
        width: Option<oer_tools_analysis_riscv_decode::Width>,
        #[command(flatten)]
        assumptions: Assumptions,
        #[command(flatten)]
        limits: InProcessOptions,
    },
    /// Analyze every function of captured libraries in this process and report
    /// references through relocations, resolved transfers and stored-address
    /// candidates for the named functions.
    Callers {
        /// Repeat; a function names its input by position.
        #[arg(long = "input", required = true, value_name = "ROLE=PATH", value_parser = BindingParser::<B>::new())]
        inputs: Vec<B>,
        /// A symbol name whose references to report; repeat for several.
        #[arg(long = "symbol", required = true, value_name = "NAME")]
        symbols: Vec<String>,
        #[command(flatten)]
        assumptions: Assumptions,
        #[command(flatten)]
        limits: InProcessOptions,
    },
    /// Compare two builds of the same firmware by their MMIO behavior: for
    /// each function, the accesses inside the `--range` windows that one
    /// build has and the other lacks. Symbol hashes, code layout, branch
    /// offsets and the addresses of loaded data do not differ; a stored
    /// image address does only where no sized symbol names it.
    MmioDiff {
        /// The old build; repeat.
        #[arg(long = "old", required = true, value_name = "ROLE=PATH", value_parser = BindingParser::<B>::new())]
        old: Vec<B>,
        /// The new build; repeat.
        #[arg(long = "new", required = true, value_name = "ROLE=PATH", value_parser = BindingParser::<B>::new())]
        new: Vec<B>,
        /// START:LENGTH MMIO window; repeat for several.
        #[arg(long = "range", required = true, value_parser = parse_range)]
        ranges: Vec<oer_tools_analysis_blobray_domain::ImageRegion>,
        #[command(flatten)]
        assumptions: Assumptions,
        #[command(flatten)]
        limits: InProcessOptions,
    },
    /// Name, for each file of captured inputs (each archive member), the
    /// architecture it declares, the declared names the decoder does not
    /// decode, and each encoding of its functions outside the set it is
    /// read by, with its place and function.
    InstructionSets {
        /// Repeat; a file names its input by ROLE.
        #[arg(long = "input", required = true, value_name = "ROLE=PATH", value_parser = BindingParser::<B>::new())]
        inputs: Vec<B>,
        /// Read the files of the input ROLE that declare no architecture
        /// (`Tag_RISCV_arch`) as this ISA string declares (`rv32imc`); a
        /// file that declares one is read by its own. Repeat for other
        /// inputs; a file of an input without it that declares none is
        /// refused.
        #[arg(long = "isa", value_name = "ROLE=ISA", value_parser = parse_role_isa)]
        isa: Vec<RoleIsa>,
        #[command(flatten)]
        limits: InProcessOptions,
    },
    /// List the defined function and data symbols of captured inputs with
    /// member, section, address, size and their `ROLE[member]::name` citation.
    Symbols {
        /// Repeat; a citation names its input by ROLE.
        #[arg(long = "input", required = true, value_name = "ROLE=PATH", value_parser = BindingParser::<B>::new())]
        inputs: Vec<B>,
        /// A substring of the name, or a whole-name pattern with `*`.
        #[arg(long = "match", value_name = "PATTERN")]
        pattern: Option<String>,
        #[command(flatten)]
        limits: InProcessOptions,
    },
    /// List the NUL-terminated text in the read-only data sections of
    /// captured inputs, with member, section and offset.
    Strings {
        /// Repeat; a string names its input by position.
        #[arg(long = "input", required = true, value_name = "ROLE=PATH", value_parser = BindingParser::<B>::new())]
        inputs: Vec<B>,
        /// Only this archive member.
        #[arg(long = "object", value_name = "MEMBER")]
        object: Option<String>,
        /// The shortest string reported.
        #[arg(long = "min-length", default_value_t = app::symbols::MIN_STRING)]
        min_length: std::num::NonZeroUsize,
        #[command(flatten)]
        limits: InProcessOptions,
    },
    /// Analyze every function of captured inputs in this process and report
    /// the argument registers a0..a7 at every call site of the named
    /// functions: constants, symbols, the caller's own arguments or unknown.
    CallArguments {
        /// Repeat; a function names its input by position.
        #[arg(long = "input", required = true, value_name = "ROLE=PATH", value_parser = BindingParser::<B>::new())]
        inputs: Vec<B>,
        /// A called function's name; repeat for several.
        #[arg(long = "symbol", required = true, value_name = "NAME")]
        symbols: Vec<String>,
        #[command(flatten)]
        assumptions: Assumptions,
        #[command(flatten)]
        limits: InProcessOptions,
    },
    /// Analyze every function of captured inputs in this process and report
    /// every value that reaches one parameter of one function: the argument
    /// at each direct call, followed to the callers' callers where it is
    /// the caller's own parameter, each with its chain of sites, or the
    /// site and cause that stopped it.
    ParameterOrigins {
        /// Repeat; a function names its input by position.
        #[arg(long = "input", required = true, value_name = "ROLE=PATH", value_parser = BindingParser::<B>::new())]
        inputs: Vec<B>,
        /// The function whose parameter is followed.
        #[arg(long = "symbol", required = true, value_name = "NAME")]
        symbol: String,
        /// The parameter: its argument register `a<N>`, 0 to 7.
        #[arg(long = "parameter", required = true, value_name = "N", value_parser = clap::value_parser!(u8).range(0..8))]
        parameter: u8,
        /// Also report where the function's own body stores the parameter,
        /// with each store's address as the analysis holds it.
        #[arg(long = "stores")]
        stores: bool,
        /// ADDRESS=VALUE@SOURCE: the aligned word at ADDRESS holds VALUE at
        /// every load, whatever the file holds. SOURCE is the caller's text
        /// for where the claim comes from. Repeat for more.
        #[arg(long = "constant-word", value_name = "ADDRESS=VALUE@SOURCE", value_parser = parse_constant_word)]
        constant_words: Vec<Declaration>,
        /// START:LENGTH@SOURCE: the file bytes of a writable section's
        /// range are constant. Repeat for more.
        #[arg(long = "constant-bytes", value_name = "START:LENGTH@SOURCE", value_parser = parse_constant_bytes)]
        constant_bytes: Vec<Declaration>,
        #[command(flatten)]
        assumptions: Assumptions,
        #[command(flatten)]
        limits: InProcessOptions,
    },
}

impl<B: Binding> Command<B> {
    /// The names this command takes as a query, each of which some input
    /// must hold before the analysis runs.
    fn named(&self) -> Vec<app::names::Named> {
        use app::names::{Held, Named};
        let named = |option, held, names: &[String]| Named {
            option,
            held,
            names: names.to_vec(),
        };
        match self {
            Command::RegisterAccesses {
                call_results,
                functions,
                ..
            } => vec![
                named("--call-results", Held::Symbol, call_results),
                named("--function", Held::Function, functions),
            ],
            Command::FunctionRecords { functions, .. } => {
                vec![named("--function", Held::Function, functions)]
            }
            Command::Callers { symbols, .. } | Command::CallArguments { symbols, .. } => {
                vec![named("--symbol", Held::Symbol, symbols)]
            }
            Command::ParameterOrigins { symbol, .. } => {
                vec![named(
                    "--symbol",
                    Held::Symbol,
                    std::slice::from_ref(symbol),
                )]
            }
            Command::FieldAccesses { .. }
            | Command::InstructionSets { .. }
            | Command::MmioDiff { .. }
            | Command::Symbols { .. }
            | Command::Strings { .. } => Vec::new(),
        }
    }
}

/// The `--group-by` key of `register-accesses`.
#[derive(Clone, Copy, ValueEnum)]
enum GroupKey {
    Address,
    Function,
}

impl GroupKey {
    fn by(self) -> app::access_groups::GroupBy {
        match self {
            Self::Address => app::access_groups::GroupBy::Address,
            Self::Function => app::access_groups::GroupBy::Function,
        }
    }
}

/// The work one command may spend when `--max-work-units` does not say:
/// 10⁹ units, a bound on a run rather than a measured need. A program that
/// runs Blobray for its own analysis passes its own figure.
const WORK_UNITS: u64 = 1_000_000_000;

/// Cooperative limits of an operation that runs in this process.
#[derive(clap::Args)]
struct InProcessOptions {
    /// The analysis's name in the report: `blobray-cli`, or the one a
    /// program that runs Blobray for its own analysis gives.
    #[arg(long, default_value = "blobray-cli")]
    analysis_profile: String,
    /// The work units the operation may spend.
    #[arg(long, default_value_t = WORK_UNITS)]
    max_work_units: u64,
}

/// A field's displacement as the command line gives it: a signed 32-bit
/// number of bytes, the input's one step to its type.
fn parse_displacement(
    text: &str,
) -> std::result::Result<oer_tools_analysis_address::Displacement, String> {
    text.parse::<i32>()
        .map(oer_tools_analysis_address::Displacement::new)
        .map_err(|error| format!("{text}: {error}"))
}

fn parse_width(text: &str) -> std::result::Result<oer_tools_analysis_riscv_decode::Width, String> {
    use oer_tools_analysis_riscv_decode::Width;
    let width: u8 = text.parse().map_err(|error| format!("{error}"))?;
    match width {
        1 => Ok(Width::Byte),
        2 => Ok(Width::Half),
        4 => Ok(Width::Word),
        _ => Err(format!("{width}: a load or store moves 1, 2 or 4 bytes")),
    }
}

impl InProcessOptions {
    fn resources(&self, control: &Work, limited: AnalysisLimited) -> AnalysisResources {
        AnalysisResources::new(
            &self.analysis_profile,
            OperationLimits {
                work_units: self.max_work_units,
            },
            AnalysisUsage {
                work_units: control.spent(),
            },
            limited,
        )
    }
    /// The operation's work limit.
    fn control(&self) -> Work {
        Work::new(self.max_work_units)
    }
}

/// The command line `args` (the program's name first) run over the inputs
/// `files` gives, its answer on standard output and a failure on standard
/// error: the whole program of a `blobray` whose inputs are bindings `B`.
pub fn blobray<B: Binding>(args: &[OsString], files: &mut impl Inputs<B>) -> ExitCode {
    if args.len() == 2 && args[1] == command_tree::REQUEST {
        print!("{}", command_tree::json::<B>());
        return ExitCode::SUCCESS;
    }
    let cli = match Cli::<B>::try_parse_from(args) {
        Ok(cli) => cli,
        Err(error) => {
            if let Some(json) = parse_error_json(args, &error) {
                eprintln!("{json}");
            } else {
                let _ = error.print();
            }
            return ExitCode::from(error.exit_code() as u8);
        }
    };
    match run(
        cli.command,
        files,
        Answer {
            format: cli.format,
            sink: &mut std::io::stdout().lock(),
        },
    ) {
        Ok(status) => status,
        Err(error) => {
            eprintln!("{}", rendered_error(&error, cli.format));
            ExitCode::from(exit_status(error.code))
        }
    }
}

/// The line a failed run writes to standard error in `format`.
fn rendered_error(error: &Error, format: Format) -> String {
    match format {
        Format::Human => format!("blobray: {error}"),
        Format::Json => serde_json::json!({"schema": 1, "error": error}).to_string(),
    }
}

/// The exit status of a run that failed with `code`: 1 a request the
/// inputs refuse (an absent name, a conflict), 3 an input that cannot be
/// read or a file system that failed (`Io`, and `DiskFull`, which only an
/// I/O error produces), 4 a spent work or memory budget, 70 a fault of the tool itself. Clap's usage errors are 2.
///
/// These are refusals, not unreadable inputs: the bytes are what they claim.
/// - `Incompatible`: a well-formed input outside what the requested
///   operation reads (a compressed data section, data of an object or
///   section outside the profile, a function `mmio-diff` cannot fingerprint).
/// - `Unavailable`: the request asks for what the inputs do not hold (an
///   object whose bytes its container does not carry, an audit without a
///   fixed point).
/// - `NeedsExtent`: the request names data without a size; it needs an
///   explicit range or a sized symbol.
///
/// A function the analysis cannot read (no size, outside the profile, in
/// an object outside it) is no error: it is reported blocked with its
/// reason, and the run goes on.
fn exit_status(code: ErrorCode) -> u8 {
    match code {
        ErrorCode::Integrity | ErrorCode::Io | ErrorCode::DiskFull => 3,
        ErrorCode::ResourceLimited | ErrorCode::LocalBudgetExceeded(_) => 4,
        ErrorCode::Invariant => 70,
        ErrorCode::InvalidRequest
        | ErrorCode::NotFound
        | ErrorCode::Incompatible
        | ErrorCode::Unavailable
        | ErrorCode::NeedsExtent
        | ErrorCode::Conflict => 1,
    }
}

/// Only an error's presentation examines argv outside clap. Even a flag
/// after an invalid command or option must select the machine error format.
fn parse_error_json(args: &[OsString], error: &clap::Error) -> Option<String> {
    let json = args.iter().any(|argument| argument == "--format=json")
        || args
            .windows(2)
            .any(|pair| pair[0] == "--format" && pair[1] == "json");
    (error.use_stderr() && json)
        .then(|| serde_json::json!({"schema": 1, "error": invalid(&error.to_string())}).to_string())
}

/// How a command answers: its answer written to `sink` in `format`.
struct Answer<'a, W> {
    format: Format,
    sink: &'a mut W,
}

/// The command's body over the inputs `files` gives, answered as `answer`
/// says.
fn run<B: Binding>(
    command: Command<B>,
    files: &mut impl Inputs<B>,
    answer: Answer<'_, impl Write>,
) -> Result<ExitCode> {
    let Answer { format, sink } = answer;
    let named = command.named();
    match command {
        Command::RegisterAccesses {
            inputs,
            ranges,
            call_results,
            symbolic_stores,
            addresses,
            functions,
            analyze_named,
            group_by,
            assumptions,
            limits,
        } => {
            let analyzed = if analyze_named {
                functions.clone()
            } else {
                Vec::new()
            };
            let words = addresses
                .into_iter()
                .map(|address| {
                    u32::try_from(address)
                        .map(|address| address & !3)
                        .map_err(|_| invalid("--address exceeds 32 bits"))
                })
                .collect::<Result<Vec<_>>>()?;
            let filter = app::access_groups::AccessFilter { words, functions };
            register_accesses(
                parse_inputs(files, inputs, &assumptions.isa)?,
                RegisterQuery {
                    named: &named,
                    ranges,
                    filter,
                    group_by: group_by.map(GroupKey::by),
                },
                app::library::Assumptions {
                    functions: &analyzed,
                    call_results: &call_results,
                    symbolic_stores,
                    ..assumptions.analysis()?
                },
                limits,
                files,
                Answer { format, sink },
            )
        }
        Command::FunctionRecords {
            inputs,
            functions,
            assumptions,
            limits,
        } => function_records(
            parse_inputs(files, inputs, &assumptions.isa)?,
            &named,
            functions,
            assumptions.analysis()?,
            limits,
            files,
            Answer { format, sink },
        ),
        Command::FieldAccesses {
            inputs,
            offset,
            width,
            assumptions,
            limits,
        } => field_accesses(
            parse_inputs(files, inputs, &assumptions.isa)?,
            offset,
            width,
            assumptions.analysis()?,
            limits,
            files,
            Answer { format, sink },
        ),
        Command::Callers {
            inputs,
            symbols,
            assumptions,
            limits,
        } => callers(
            parse_inputs(files, inputs, &assumptions.isa)?,
            &named,
            symbols,
            assumptions.analysis()?,
            limits,
            files,
            Answer { format, sink },
        ),
        Command::CallArguments {
            inputs,
            symbols,
            assumptions,
            limits,
        } => call_arguments(
            parse_inputs(files, inputs, &assumptions.isa)?,
            &named,
            symbols,
            assumptions.analysis()?,
            limits,
            files,
            Answer { format, sink },
        ),
        Command::ParameterOrigins {
            inputs,
            symbol,
            parameter,
            stores,
            constant_words,
            constant_bytes,
            assumptions,
            limits,
        } => {
            let declarations: Vec<Declaration> =
                constant_words.into_iter().chain(constant_bytes).collect();
            let analysis = app::library::Assumptions {
                declarations: &declarations,
                ..assumptions.analysis()?
            };
            parameter_origins(
                parse_inputs(files, inputs, &assumptions.isa)?,
                &named,
                Question {
                    symbol,
                    parameter,
                    stores,
                },
                analysis,
                limits,
                files,
                Answer { format, sink },
            )
        }
        Command::MmioDiff {
            old,
            new,
            ranges,
            assumptions,
            limits,
        } => {
            let old = given(files, old, &assumptions.isa)?;
            let new = given(files, new, &assumptions.isa)?;
            every_role_named(&assumptions.isa, &[&old, &new])?;
            mmio_diff(
                old,
                new,
                ranges,
                assumptions.analysis()?,
                limits,
                files,
                Answer { format, sink },
            )
        }
        Command::InstructionSets {
            inputs,
            isa,
            limits,
        } => instruction_sets(
            parse_inputs(files, inputs, &isa)?,
            limits,
            files,
            Answer { format, sink },
        ),
        Command::Symbols {
            inputs,
            pattern,
            limits,
        } => symbols(
            parse_inputs(files, inputs, &[])?,
            pattern,
            limits,
            files,
            Answer { format, sink },
        ),
        Command::Strings {
            inputs,
            object,
            min_length,
            limits,
        } => strings(
            parse_inputs(files, inputs, &[])?,
            object,
            min_length,
            limits,
            files,
            Answer { format, sink },
        ),
    }
}

/// Analyze the libraries `inputs` name in this process and print every
/// access of the field at `offset` (of `width` bytes, when given).
fn field_accesses(
    inputs: Vec<Given>,
    offset: oer_tools_analysis_address::Displacement,
    width: Option<oer_tools_analysis_riscv_decode::Width>,
    assumptions: app::library::Assumptions<'_>,
    limits: InProcessOptions,
    files: &mut impl Files,
    answer: Answer<'_, impl Write>,
) -> Result<ExitCode> {
    let Answer { format, sink } = answer;
    let executables = inputs
        .iter()
        .map(|input| {
            files
                .read(&input.path)
                .map(|bytes| app::in_process::Executable::reading(bytes, input.undeclared.clone()))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut control = limits.control();
    let mut functions = Vec::new();
    let mut blocked = Vec::new();
    let summary = app::library::field_accesses(
        &executables,
        assumptions,
        offset,
        width,
        &app::sets::Riscv,
        &mut control,
        &mut |result, _| {
            match result {
                app::library::FunctionResult::Matched(function) => functions.push(function.clone()),
                app::library::FunctionResult::Blocked { function, .. } => {
                    blocked.push(function.clone())
                }
            }
            Ok(())
        },
    )?;
    let limited = summary.analysis.limited.clone();
    let unknown_addresses = summary.unknown_addresses;
    let app::library::QuerySummary {
        partial,
        partial_causes,
        gaps,
        ..
    } = summary.analysis;
    let mut out = std::io::BufWriter::new(sink);
    match format {
        Format::Json => {
            let document = crate::wire::FieldAccessesDocument {
                schema: crate::wire::FIELD_ACCESSES_SCHEMA,
                analysis_resources: limits.resources(&control, limited),
                inputs: inputs
                    .iter()
                    .zip(&executables)
                    .map(|(input, executable)| crate::wire::RegisterAccessInput {
                        role: input.role.clone(),
                        sha256: executable.id().clone(),
                    })
                    .collect(),
                abi: assumptions.abi,
                call_summaries: assumptions.call_summaries,
                pointer_chains: assumptions.pointer_chains,
                read_only: assumptions.read_only.to_vec(),
                offset: i64::from(offset.get()),
                width: width.map(|width| width.bytes()),
                functions,
                blocked,
                partial,
                partial_causes,
                gaps,
                unknown_addresses,
            };
            serde_json::to_writer(&mut out, &document).map_err(json_error)?;
            writeln!(out).map_err(io_error)?;
        }
        Format::Human => {
            for function in &functions {
                let name = function
                    .function
                    .name
                    .as_deref()
                    .map(String::from_utf8_lossy)
                    .unwrap_or_default();
                for access in &function.accesses {
                    let root = match &access.root {
                        app::field::FieldRoot::Symbol {
                            name: Some(name), ..
                        } => name.clone(),
                        other => format!("{other:?}"),
                    };
                    writeln!(
                        out,
                        "{name} (input {}) +{}: {:?} width {} {root} {:?}",
                        function.function.input,
                        access.offset,
                        access.access,
                        access.width,
                        access.path,
                    )
                    .map_err(io_error)?;
                }
            }
            writeln!(
                out,
                "{} functions access the field; {} functions blocked; {partial} functions analyzed incompletely{}; {gaps} gaps; {unknown_addresses} accesses at unknown addresses",
                functions.len(),
                blocked.len(),
                crate::partial::human(&partial_causes),
            )
            .map_err(io_error)?;
            if assumptions.abi.is_none() && unknown_addresses > 0 {
                writeln!(
                    out,
                    "without --abi riscv-integer every register is unknown after a call the analysis cannot follow; accesses through a preserved register then have no address"
                )
                .map_err(io_error)?;
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Analyze the libraries `inputs` name in this process and print the complete
/// records of the functions `names` names.
fn function_records(
    inputs: Vec<Given>,
    named: &[app::names::Named],
    names: Vec<String>,
    assumptions: app::library::Assumptions<'_>,
    limits: InProcessOptions,
    files: &mut impl Files,
    answer: Answer<'_, impl Write>,
) -> Result<ExitCode> {
    let Answer { format, sink } = answer;
    let executables = inputs
        .iter()
        .map(|input| {
            files
                .read(&input.path)
                .map(|bytes| app::in_process::Executable::reading(bytes, input.undeclared.clone()))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut control = limits.control();
    app::names::refuse_absent(&executables, named, &mut control)?;
    // Image names are presentation, built before the analysis on the same
    // control: one budget for the whole operation, and a completed analysis
    // is never lost to them.
    let images = match format {
        Format::Human => executables
            .iter()
            .map(|executable| {
                app::symbols::image_symbols(executable, &mut control)
                    .map(|symbols| symbols.map(crate::listing::ImageSymbols::new))
            })
            .collect::<Result<Vec<_>>>()?,
        Format::Json => Vec::new(),
    };
    // The string sections the named functions' objects hold, read on the
    // same control before the analysis, like the image names.
    let strings = match format {
        Format::Human => app::symbols::string_sections(&executables, &names, &mut control)?,
        Format::Json => std::collections::BTreeMap::new(),
    };
    let wanted = |function: &oer_tools_analysis_blobray_domain::LibraryFunction| {
        function
            .name
            .as_deref()
            .is_some_and(|name| names.iter().any(|wanted| wanted.as_bytes() == name))
    };
    let mut functions = Vec::new();
    let mut limited = app::library::analyze_library(
        &executables,
        app::library::Assumptions {
            functions: &names,
            ..assumptions
        },
        &app::sets::Riscv,
        &mut control,
        &mut |outcome, _| {
            match outcome {
                app::library::LibraryOutcome::Analyzed(analyzed) if wanted(analyzed.function) => {
                    functions.push(crate::wire::NamedFunction::Analyzed {
                        function: analyzed.function.clone(),
                        complete: analyzed.complete(),
                        coverage: analyzed.coverage,
                        semantics: analyzed.semantics,
                        records: analyzed.records.to_vec(),
                        jump_tables: analyzed.jump_tables.to_vec(),
                    });
                }
                app::library::LibraryOutcome::Blocked {
                    function, reason, ..
                } if wanted(function) => {
                    functions.push(crate::wire::NamedFunction::Blocked {
                        function: function.clone(),
                        reason,
                    });
                }
                _ => {}
            }
            Ok(())
        },
    )?;
    let mut projected = AnalysisLimited::default();
    for function in &functions {
        if let crate::wire::NamedFunction::Analyzed { records, .. } = function {
            for record in records {
                if let oer_tools_analysis_riscv_model::FunctionRecord::SemanticGap {
                    reason, ..
                } = record
                    && let Some(reason) = LimitReason::semantic_gap(*reason)
                {
                    projected.result(reason);
                }
            }
        }
    }
    limited.project_results(&projected);
    let mut out = std::io::BufWriter::new(sink);
    match format {
        Format::Json => {
            let document = crate::wire::FunctionRecordsDocument {
                schema: crate::wire::FUNCTION_RECORDS_SCHEMA,
                analysis_resources: limits.resources(&control, limited),
                inputs: inputs
                    .iter()
                    .zip(&executables)
                    .map(|(input, executable)| crate::wire::RegisterAccessInput {
                        role: input.role.clone(),
                        sha256: executable.id().clone(),
                    })
                    .collect(),
                abi: assumptions.abi,
                call_summaries: assumptions.call_summaries,
                pointer_chains: assumptions.pointer_chains,
                read_only: assumptions.read_only.to_vec(),
                functions,
            };
            serde_json::to_writer(&mut out, &document).map_err(json_error)?;
            writeln!(out).map_err(io_error)?;
        }
        Format::Human => {
            for function in &functions {
                match function {
                    crate::wire::NamedFunction::Analyzed {
                        function,
                        complete,
                        records,
                        jump_tables,
                        ..
                    } => writeln!(
                        out,
                        "{} (input {}): {} records, {}",
                        String::from_utf8_lossy(function.name.as_deref().unwrap_or_default()),
                        function.input,
                        records.len(),
                        if *complete { "complete" } else { "incomplete" }
                    )
                    .and_then(|()| {
                        crate::listing::listing(
                            records,
                            images.get(function.input as usize).and_then(Option::as_ref),
                            &app::symbols::referenced_strings(function, records, &strings),
                        )
                        .iter()
                        .try_for_each(|line| writeln!(out, "{line}"))
                    })
                    .and_then(|()| {
                        jump_tables.iter().try_for_each(|table| {
                            writeln!(out, "{}", crate::jump_table::human(table))
                        })
                    }),
                    crate::wire::NamedFunction::Blocked { function, reason } => {
                        writeln!(
                            out,
                            "{} (input {}): blocked: {reason}",
                            String::from_utf8_lossy(function.name.as_deref().unwrap_or_default()),
                            function.input
                        )
                    }
                }
                .map_err(io_error)?;
            }
        }
    }
    out.flush().map_err(io_error)?;
    Ok(ExitCode::SUCCESS)
}

/// Compare the MMIO behavior of the builds `old` and `new` names.
fn mmio_diff(
    old: Vec<Given>,
    new: Vec<Given>,
    ranges: Vec<oer_tools_analysis_blobray_domain::ImageRegion>,
    assumptions: app::library::Assumptions<'_>,
    limits: InProcessOptions,
    files: &mut impl Files,
    answer: Answer<'_, impl Write>,
) -> Result<ExitCode> {
    let Answer { format, sink } = answer;
    let mut read = |inputs: Vec<Given>| -> Result<(Vec<Given>, Vec<app::in_process::Executable>)> {
        let executables = inputs
            .iter()
            .map(|input| {
                files.read(&input.path).map(|bytes| {
                    app::in_process::Executable::reading(bytes, input.undeclared.clone())
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok((inputs, executables))
    };
    let (old_inputs, old) = read(old)?;
    let (new_inputs, new) = read(new)?;
    let mut control = limits.control();
    let (diff, limited) = app::mmio_diff::mmio_diff(
        &old,
        &new,
        assumptions,
        &ranges,
        &app::sets::Riscv,
        &mut control,
    )?;
    let mut out = std::io::BufWriter::new(sink);
    match format {
        Format::Json => {
            let document = crate::wire::MmioDiffDocument {
                schema: crate::wire::MMIO_DIFF_SCHEMA,
                analysis_resources: limits.resources(&control, limited),
                old: described(&old_inputs, &old),
                new: described(&new_inputs, &new),
                abi: assumptions.abi,
                call_summaries: assumptions.call_summaries,
                pointer_chains: assumptions.pointer_chains,
                read_only: assumptions.read_only.to_vec(),
                diff,
            };
            serde_json::to_writer(&mut out, &document).map_err(json_error)?;
            writeln!(out).map_err(io_error)?;
        }
        Format::Human => {
            out.write_all(crate::mmio::render(&diff).as_bytes())
                .map_err(io_error)?;
        }
    }
    out.flush().map_err(io_error)?;
    Ok(ExitCode::SUCCESS)
}

/// List the symbols of `inputs`, optionally those `pattern` selects.
fn symbols(
    inputs: Vec<Given>,
    pattern: Option<String>,
    limits: InProcessOptions,
    files: &mut impl Files,
    answer: Answer<'_, impl Write>,
) -> Result<ExitCode> {
    let Answer { format, sink } = answer;
    let executables = inputs
        .iter()
        .map(|input| {
            files
                .read(&input.path)
                .map(|bytes| app::in_process::Executable::reading(bytes, input.undeclared.clone()))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut control = limits.control();
    let mut rows = Vec::new();
    for (index, (input, executable)) in inputs.iter().zip(&executables).enumerate() {
        let inventory = app::captured::inventory(executable, &mut control)?;
        rows.extend(app::symbols::rows(
            index as u64,
            &input.role,
            &inventory,
            pattern.as_deref(),
        ));
    }
    let mut out = std::io::BufWriter::new(sink);
    match format {
        Format::Json => {
            let document = crate::wire::SymbolsDocument {
                schema: crate::wire::SYMBOLS_SCHEMA,
                analysis_resources: limits.resources(&control, AnalysisLimited::default()),
                inputs: described(&inputs, &executables),
                symbols: rows,
            };
            serde_json::to_writer(&mut out, &document).map_err(json_error)?;
            writeln!(out).map_err(io_error)?;
        }
        Format::Human => {
            for row in &rows {
                writeln!(
                    out,
                    "{:#010x} {:>6x} {:<8} {:<6} {:<24} {}",
                    row.address,
                    row.size,
                    row.kind,
                    row.binding,
                    row.section.as_deref().unwrap_or("-"),
                    row.citation
                )
                .map_err(io_error)?;
            }
        }
    }
    out.flush().map_err(io_error)?;
    Ok(ExitCode::SUCCESS)
}

/// Name the set each file of `inputs` is read by and its encodings outside
/// it; a file that declares none is read as `isa`, or refused.
fn instruction_sets(
    inputs: Vec<Given>,
    limits: InProcessOptions,
    files: &mut impl Files,
    answer: Answer<'_, impl Write>,
) -> Result<ExitCode> {
    let Answer { format, sink } = answer;
    let executables = inputs
        .iter()
        .map(|input| {
            files
                .read(&input.path)
                .map(|bytes| app::in_process::Executable::reading(bytes, input.undeclared.clone()))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut control = limits.control();
    let sets = app::instruction_sets::instruction_sets(&executables, &mut control)?;
    let mut out = std::io::BufWriter::new(sink);
    match format {
        Format::Json => {
            let document = crate::wire::InstructionSetsDocument {
                analysis_resources: limits.resources(&control, AnalysisLimited::default()),
                inputs: described(&inputs, &executables),
                sets,
            };
            serde_json::to_writer(&mut out, &document).map_err(json_error)?;
            writeln!(out).map_err(io_error)?;
        }
        Format::Human => {
            for (input, set) in inputs.iter().zip(&sets) {
                for file in &set.files {
                    out.write_all(
                        instruction_sets_human(&input.role, &input.undeclared, file).as_bytes(),
                    )
                    .map_err(io_error)?;
                }
                if let Some(census) = &set.census {
                    out.write_all(census_human(&input.role, census).as_bytes())
                        .map_err(io_error)?;
                }
            }
        }
    }
    out.flush().map_err(io_error)?;
    Ok(ExitCode::SUCCESS)
}

/// One file of the input `role` as `instruction-sets` prints it: the set
/// it declares, or the one its input reads it as (`undeclared`), the
/// declared names the decoder does not decode and each encoding outside its
/// set.
fn instruction_sets_human(
    role: &str,
    undeclared: &app::sets::Undeclared,
    file: &app::instruction_sets::FileSets,
) -> String {
    let mut text = match &file.member {
        Some(member) => format!("{role}[{member}]: "),
        None => format!("{role}: "),
    };
    // The encodings outside the set the file is read by; a file counted
    // alone has none, and every undeclared file is in its input's census.
    let outside = match &file.read {
        app::instruction_sets::Read::Set { outside }
        | app::instruction_sets::Read::SetAndCensus { outside } => outside.as_slice(),
        app::instruction_sets::Read::Census => &[][..],
    };
    match (&file.declared, undeclared, &file.read) {
        (Some(declared), _, _) => text.push_str(&format!("declared {declared}\n")),
        // Counted alone: its encodings are in its input's census.
        (None, _, app::instruction_sets::Read::Census) => {
            text.push_str("undeclared, counted\n");
        }
        (None, app::sets::Undeclared::ReadAs { written, .. }, _) => {
            text.push_str(&format!("undeclared, read as {written}\n"));
        }
        // The application reads a file by a set exactly where it declares
        // one or its input is given one.
        (None, app::sets::Undeclared::Refused, _) => text.push_str("undeclared\n"),
    }
    if !file.not_decoded.is_empty() {
        text.push_str(&format!("  not decoded: {}\n", file.not_decoded.join(", ")));
    }
    for outside in outside {
        let needs = match &outside.needs {
            app::instruction_sets::Needs::Extensions { names } => {
                format!("needs {}", names.join(", "))
            }
            app::instruction_sets::Needs::Undefined => "undefined".to_owned(),
        };
        let width = usize::from(outside.length) * 2;
        text.push_str(&format!(
            "  outside: {:#010x} {}: {:#0w$x} {needs}\n",
            outside.address,
            outside.function,
            outside.encoding,
            w = width + 2,
        ));
    }
    text
}

/// The census of the input `role` as `instruction-sets` prints it: the
/// smallest set in the form `--isa` takes, each extension with its count
/// and first sites, and each undefined encoding.
fn census_human(role: &str, census: &app::instruction_sets::Census) -> String {
    let site = |site: &app::instruction_sets::Site| {
        let width = usize::from(site.length) * 2 + 2;
        let place = match &site.member {
            Some(member) => format!("{role}[{member}]::{}", site.function),
            None => format!("{role}::{}", site.function),
        };
        format!("{place} {:#010x} {:#0width$x}", site.address, site.encoding)
    };
    let mut text = format!(
        "{role}: census, the smallest set: --isa {role}={}\n",
        census.smallest
    );
    // A given set wider than the code: the names no encoding needs.
    if !census.unneeded.is_empty() {
        text.push_str(&format!(
            "  given and needed by no encoding: {}\n",
            census.unneeded.join(", ")
        ));
    }
    for need in &census.extensions {
        text.push_str(&format!(
            "  {}: {} encodings; first: {}\n",
            need.extension,
            need.encodings,
            need.first.iter().map(site).collect::<Vec<_>>().join(", ")
        ));
    }
    for undefined in &census.undefined {
        text.push_str(&format!("  undefined: {}\n", site(undefined)));
    }
    text
}

/// List the strings of the read-only data sections of `inputs`.
fn strings(
    inputs: Vec<Given>,
    member: Option<String>,
    minimum: std::num::NonZeroUsize,
    limits: InProcessOptions,
    files: &mut impl Files,
    answer: Answer<'_, impl Write>,
) -> Result<ExitCode> {
    let Answer { format, sink } = answer;
    let executables = inputs
        .iter()
        .map(|input| {
            files
                .read(&input.path)
                .map(|bytes| app::in_process::Executable::reading(bytes, input.undeclared.clone()))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut control = limits.control();
    let rows = app::symbols::string_rows(&executables, member.as_deref(), minimum, &mut control)?;
    let mut out = std::io::BufWriter::new(sink);
    match format {
        Format::Json => {
            let document = crate::wire::StringsDocument {
                schema: crate::wire::STRINGS_SCHEMA,
                analysis_resources: limits.resources(&control, AnalysisLimited::default()),
                inputs: described(&inputs, &executables),
                strings: rows,
            };
            serde_json::to_writer(&mut out, &document).map_err(json_error)?;
            writeln!(out).map_err(io_error)?;
        }
        Format::Human => {
            for row in &rows {
                writeln!(
                    out,
                    "{}[{}] {}+{:#x}: \"{}\"",
                    inputs[row.input as usize].role,
                    row.member.as_deref().unwrap_or(""),
                    row.section.as_deref().unwrap_or("-"),
                    row.offset,
                    row.text
                )
                .map_err(io_error)?;
            }
        }
    }
    out.flush().map_err(io_error)?;
    Ok(ExitCode::SUCCESS)
}

/// Each input's role and content identity.
fn described(
    inputs: &[Given],
    executables: &[app::in_process::Executable],
) -> Vec<crate::wire::RegisterAccessInput> {
    inputs
        .iter()
        .zip(executables)
        .map(|(input, executable)| crate::wire::RegisterAccessInput {
            role: input.role.clone(),
            sha256: executable.id().clone(),
        })
        .collect()
}

fn io_error(e: std::io::Error) -> Error {
    oer_tools_analysis_riscv_model::storage_io(e)
}

fn invalid(message: &str) -> Error {
    Error::new(ErrorCode::InvalidRequest, message)
}

/// One input, at the file it names.
pub struct Input {
    pub role: String,
    pub path: PathBuf,
    /// The ISA string the binding itself names for the input's files that
    /// declare no architecture (a pinned artifact's record); none where it
    /// names none, and `--isa ROLE=ISA` may.
    pub isa: Option<String>,
}

/// What one `--input` names, as the grammar parses it: `ROLE=` and the
/// rest, which the binding reads. The general command's is [`PathBinding`];
/// a project's command gives its own.
pub trait Binding: Clone + Send + Sync + 'static {
    /// The forms the binding takes, in a refusal.
    const FORMS: &'static str;
    /// The binding of `role` to `value`, the text after `ROLE=`, which is
    /// not empty; or what `value` lacks.
    fn parse(role: String, value: &OsStr) -> std::result::Result<Self, String>;
}

/// `ROLE=PATH`: a file the caller names.
#[derive(Clone, Debug, PartialEq)]
pub struct PathBinding {
    pub role: String,
    pub path: PathBuf,
}

impl Binding for PathBinding {
    const FORMS: &'static str = "ROLE=PATH";

    fn parse(role: String, value: &OsStr) -> std::result::Result<Self, String> {
        Ok(Self {
            role,
            path: PathBuf::from(value),
        })
    }
}

/// The grammar's parser of a binding `B`: the role before the first `=`,
/// UTF-8, and a value after it that is not empty, which `B` reads.
#[derive(Clone)]
struct BindingParser<B>(std::marker::PhantomData<B>);

impl<B> BindingParser<B> {
    fn new() -> Self {
        Self(std::marker::PhantomData)
    }
}

impl<B: Binding> clap::builder::TypedValueParser for BindingParser<B> {
    type Value = B;

    fn parse_ref(
        &self,
        command: &clap::Command,
        argument: Option<&clap::Arg>,
        value: &OsStr,
    ) -> std::result::Result<B, clap::Error> {
        parse_binding::<B>(value).map_err(|refusal| {
            let argument = argument.map_or_else(String::new, ToString::to_string);
            clap::Error::raw(
                clap::error::ErrorKind::ValueValidation,
                format!(
                    "invalid value '{}' for '{argument}': {refusal}\n",
                    value.to_string_lossy()
                ),
            )
            .with_cmd(command)
        })
    }
}

/// The binding `value` names: `ROLE=` and the rest, which `B` reads.
fn parse_binding<B: Binding>(value: &OsStr) -> std::result::Result<B, String> {
    use std::os::unix::ffi::OsStrExt;
    let bytes = value.as_bytes();
    let split = bytes
        .iter()
        .position(|b| *b == b'=')
        .ok_or_else(|| format!("expected {}", B::FORMS))?;
    let role = std::str::from_utf8(&bytes[..split])
        .map_err(|_| String::from("role must be UTF-8"))?
        .to_owned();
    if split + 1 == bytes.len() {
        return Err(String::from("input path is empty"));
    }
    B::parse(role, OsStr::from_bytes(&bytes[split + 1..]))
}

/// The bytes of the files the inputs name: the host's, or bytes in memory
/// in a test.
pub trait Files {
    /// The bytes of the file at `path`.
    fn read(&mut self, path: &std::path::Path) -> Result<Vec<u8>>;
}

/// Where the inputs a command names come from: the file each binding `B`
/// names, and its bytes.
pub trait Inputs<B>: Files {
    /// The file `binding` names.
    fn resolve(&mut self, binding: B) -> Result<Input>;
}

/// The inputs `bindings` name, each resolved by `files` in turn.
/// One `--isa ROLE=ISA`: the input it names and the ISA string.
#[derive(Clone, Debug)]
struct RoleIsa {
    role: String,
    isa: String,
}

fn parse_role_isa(text: &str) -> std::result::Result<RoleIsa, String> {
    let (role, isa) = text
        .split_once('=')
        .ok_or_else(|| String::from("expected ROLE=ISA"))?;
    Ok(RoleIsa {
        role: role.to_owned(),
        isa: isa.to_owned(),
    })
}

/// One input as a command reads it: its role, its file, and how its files
/// that declare no architecture are read (its `--isa`).
struct Given {
    role: String,
    path: PathBuf,
    undeclared: app::sets::Undeclared,
}

/// The inputs `bindings` name, each with the `--isa` of its role among
/// `isa`; every `--isa` names one of them.
///
/// # Errors
///
/// As [`given`]; `InvalidRequest`: an `--isa` names a role no input has.
fn parse_inputs<B>(
    files: &mut impl Inputs<B>,
    bindings: Vec<B>,
    isa: &[RoleIsa],
) -> Result<Vec<Given>> {
    let inputs = given(files, bindings, isa)?;
    every_role_named(isa, &[&inputs])?;
    Ok(inputs)
}

/// Refuse an `--isa` whose role none of `inputs` has.
///
/// # Errors
///
/// `InvalidRequest`, naming the role.
fn every_role_named(isa: &[RoleIsa], inputs: &[&[Given]]) -> Result<()> {
    match isa.iter().find(|named| {
        !inputs
            .iter()
            .any(|list| list.iter().any(|input| input.role == named.role))
    }) {
        Some(named) => Err(invalid(&format!(
            "--isa {}={}: no input has the role {}",
            named.role, named.isa, named.role
        ))),
        None => Ok(()),
    }
}

/// The inputs `bindings` name, each read by the set its binding names or
/// the `--isa` of its role among `isa`, or refused without one.
///
/// # Errors
///
/// A binding does not resolve; `InvalidRequest`: an `--isa` names a role
/// twice, names another string than the input's binding, or a string that
/// is no RV32I ISA string.
fn given<B>(files: &mut impl Inputs<B>, bindings: Vec<B>, isa: &[RoleIsa]) -> Result<Vec<Given>> {
    for (index, named) in isa.iter().enumerate() {
        if isa[..index]
            .iter()
            .any(|earlier| earlier.role == named.role)
        {
            return Err(invalid(&format!("--isa names {} twice", named.role)));
        }
    }
    bindings
        .into_iter()
        .map(|binding| {
            let Input {
                role,
                path,
                isa: bound,
            } = files.resolve(binding)?;
            let given = isa
                .iter()
                .find(|named| named.role == role)
                .map(|named| named.isa.as_str());
            let read_as = match (bound.as_deref(), given) {
                (Some(bound), Some(given)) if bound != given => {
                    return Err(invalid(&format!(
                        "--isa {role}={given}: the input's binding reads it as {bound}"
                    )));
                }
                (Some(isa), _) | (None, Some(isa)) => Some(isa),
                (None, None) => None,
            };
            Ok(Given {
                undeclared: app::sets::undeclared(read_as)?,
                role,
                path,
            })
        })
        .collect()
}

fn parse_number(v: &str) -> std::result::Result<u64, String> {
    if let Some(hex) = v.strip_prefix("0x") {
        u64::from_str_radix(hex, 16)
    } else {
        v.parse::<u64>()
    }
    .map_err(|e| e.to_string())
}

fn parse_range(
    text: &str,
) -> std::result::Result<oer_tools_analysis_blobray_domain::ImageRegion, String> {
    let (start, length) = text.split_once(':').ok_or("expected START:LENGTH")?;
    Ok(oer_tools_analysis_blobray_domain::ImageRegion {
        start: u32::try_from(parse_number(start)?).map_err(|e| e.to_string())?,
        length: parse_number(length)?,
    })
}

/// The claim and its `@SOURCE` text.
fn with_source(text: &str) -> std::result::Result<(&str, String), String> {
    let (claim, source) = text
        .split_once('@')
        .ok_or("expected @SOURCE after the declaration")?;
    if source.is_empty() {
        return Err("the declaration's source is empty".into());
    }
    Ok((claim, source.to_string()))
}

fn parse_constant_word(text: &str) -> std::result::Result<Declaration, String> {
    let (claim, source) = with_source(text)?;
    let (address, value) = claim.split_once('=').ok_or("expected ADDRESS=VALUE")?;
    let address = u32::try_from(parse_number(address)?).map_err(|e| e.to_string())?;
    if !address.is_multiple_of(4) {
        return Err("the declared word is not aligned".into());
    }
    Ok(Declaration {
        declared: Declared::Word {
            address,
            value: u32::try_from(parse_number(value)?).map_err(|e| e.to_string())?,
        },
        source,
    })
}

fn parse_constant_bytes(text: &str) -> std::result::Result<Declaration, String> {
    let (claim, source) = with_source(text)?;
    let range = parse_range(claim)?;
    range
        .end()
        .ok_or("the range exceeds the RV32 address space")?;
    Ok(Declaration {
        declared: Declared::Bytes {
            start: range.start,
            length: u32::try_from(range.length).map_err(|e| e.to_string())?,
        },
        source,
    })
}

fn parse_window(text: &str) -> std::result::Result<ReadOnlyWindow, String> {
    let range = parse_range(text)?;
    range
        .end()
        .ok_or("the window exceeds the RV32 address space")?;
    Ok(ReadOnlyWindow {
        start: range.start,
        length: range.length,
    })
}

fn json_error(e: serde_json::Error) -> Error {
    invalid(&e.to_string())
}

/// What `register-accesses` asks of the analysis, besides its assumptions.
struct RegisterQuery<'a> {
    /// The names the request gives, each of which some input must hold.
    named: &'a [app::names::Named],
    ranges: Vec<oer_tools_analysis_blobray_domain::ImageRegion>,
    filter: app::access_groups::AccessFilter,
    group_by: Option<app::access_groups::GroupBy>,
}

fn register_accesses(
    inputs: Vec<Given>,
    query: RegisterQuery<'_>,
    assumptions: app::library::Assumptions<'_>,
    limits: InProcessOptions,
    files: &mut impl Files,
    answer: Answer<'_, impl Write>,
) -> Result<ExitCode> {
    let Answer { format, sink } = answer;
    let executables = inputs
        .iter()
        .map(|input| {
            files
                .read(&input.path)
                .map(|bytes| app::in_process::Executable::reading(bytes, input.undeclared.clone()))
        })
        .collect::<Result<Vec<_>>>()?;
    let roles: Vec<&str> = inputs.iter().map(|input| input.role.as_str()).collect();
    register_accesses_document(
        &roles,
        &executables,
        query,
        assumptions,
        &limits,
        Answer { format, sink },
    )
}

/// The `register-accesses` answer over `executables`, written to `sink` in
/// `format` once the whole analysis has succeeded: a failure after the first
/// record leaves `sink` untouched. The document is built in memory first.
fn register_accesses_document(
    roles: &[&str],
    executables: &[app::in_process::Executable],
    RegisterQuery {
        named,
        ranges,
        filter,
        group_by,
    }: RegisterQuery<'_>,
    assumptions: app::library::Assumptions<'_>,
    limits: &InProcessOptions,
    answer: Answer<'_, impl Write>,
) -> Result<ExitCode> {
    let Answer { format, sink } = answer;
    let mut control = limits.control();
    app::names::refuse_absent(executables, named, &mut control)?;
    let mut out: Vec<u8> = Vec::new();
    let json = matches!(format, Format::Json);
    let filtered = !filter.words.is_empty() || !filter.functions.is_empty();
    let group_by = match (group_by, json, filtered) {
        (None, false, true) => Some(app::access_groups::GroupBy::Address),
        (group_by, _, _) => group_by,
    };
    let mut groups = group_by.map(app::access_groups::AccessGroups::new);
    if json {
        let described: Vec<_> = roles
            .iter()
            .zip(executables)
            .map(|(role, executable)| crate::wire::RegisterAccessInput {
                role: (*role).to_owned(),
                sha256: executable.id().clone(),
            })
            .collect();
        write!(
            out,
            "{{\"schema\":{},\"inputs\":{},\"abi\":{},\"call_summaries\":{},\"read_only\":{}",
            crate::wire::REGISTER_ACCESSES_SCHEMA,
            serde_json::to_string(&described).map_err(json_error)?,
            serde_json::to_string(&assumptions.abi).map_err(json_error)?,
            assumptions.call_summaries,
            serde_json::to_string(assumptions.read_only).map_err(json_error)?
        )
        .map_err(io_error)?;
    }
    if json {
        if assumptions.symbolic_stores {
            out.write_all(b",\"symbolic_stores\":true")
                .map_err(io_error)?;
        }
        if assumptions.pointer_chains {
            out.write_all(b",\"pointer_chains\":true")
                .map_err(io_error)?;
        }
        if !assumptions.functions.is_empty() {
            write!(
                out,
                ",\"analyzed_functions\":{}",
                serde_json::to_string(assumptions.functions).map_err(json_error)?
            )
            .map_err(io_error)?;
        }
        if !assumptions.call_results.is_empty() {
            write!(
                out,
                ",\"call_results\":{}",
                serde_json::to_string(assumptions.call_results).map_err(json_error)?
            )
            .map_err(io_error)?;
        }
        out.write_all(b",\"records\":[").map_err(io_error)?;
    }
    let mut first = true;
    let mut projected = AnalysisLimited::default();
    let (summary, mut limited) = app::library::register_accesses(
        executables,
        assumptions,
        &ranges,
        &app::sets::Riscv,
        &mut control,
        &mut |record, _| {
            if !filter.keeps(record) {
                return Ok(());
            }
            if let Some(reason) = app::library::register_limit_reason(record) {
                projected.result(reason);
            }
            if let Some(groups) = groups.as_mut() {
                groups.add(record);
            }
            if !json
                && let oer_tools_analysis_blobray_domain::RegisterAccess::CallResult {
                    function,
                    site,
                    callee,
                    register,
                    arguments,
                    reads,
                } = record
            {
                let arguments = arguments
                    .iter()
                    .map(crate::call_arguments::human)
                    .collect::<Vec<_>>()
                    .join(", ");
                writeln!(
                    out,
                    "{} +{site:#x} {}({arguments}) -> x{register}: {}",
                    String::from_utf8_lossy(function.name.as_deref().unwrap_or(b"?")),
                    callee.name.as_deref().unwrap_or("?"),
                    crate::mmio::reads(reads)
                )
                .map_err(io_error)?;
            }
            if json {
                if !first {
                    out.write_all(b",").map_err(io_error)?;
                }
                first = false;
                serde_json::to_writer(&mut out, record).map_err(json_error)?;
            }
            Ok(())
        },
    )?;
    // Failed summaries and audits are counted as the library counted them;
    // the failure rows keep only their code, which drops a ROM summary's budget.
    projected.add_results(&summary.summary_failure_results);
    limited.project_results(&projected);
    if json {
        out.write_all(b"]").map_err(io_error)?;
        if let Some(groups) = &groups {
            write!(
                out,
                ",\"groups\":{}",
                serde_json::to_string(&groups.groups()).map_err(json_error)?
            )
            .map_err(io_error)?;
        }
        write!(
            out,
            ",\"summary\":{},\"analysis_resources\":{}}}",
            serde_json::to_string(&summary).map_err(json_error)?,
            serde_json::to_string(&limits.resources(&control, limited)).map_err(json_error)?
        )
        .map_err(io_error)?;
        writeln!(out).map_err(io_error)?;
    } else {
        if let Some(groups) = &groups {
            for line in crate::access_groups::human(groups) {
                writeln!(out, "{line}").map_err(io_error)?;
            }
        }
        for failure in &summary.signature_audit_incomplete {
            writeln!(
                out,
                "incomplete signature audit {}: {}",
                String::from_utf8_lossy(failure.function.name.as_deref().unwrap_or(b"?")),
                failure.reason
            )
            .map_err(io_error)?;
        }
        for conflict in &summary.signature_conflicts {
            writeln!(out, "signature conflict: {}", conflict.description()).map_err(io_error)?;
        }
        writeln!(
            out,
            "{} ROM/header diagnostics ({} unavailable computed ROM summaries)",
            summary.rom_signature_diagnostic_count,
            summary.rom_signature_summary_unavailable.len()
        )
        .map_err(io_error)?;
        for diagnostic in &summary.rom_signature_diagnostics {
            writeln!(
                out,
                "ROM/header {}: signature {}, {} -> {:?}, {:?}",
                String::from_utf8_lossy(diagnostic.function.name.as_deref().unwrap_or(b"?")),
                diagnostic.signature,
                crate::argument_word(diagnostic.register).map_or_else(
                    || format!("x{}", diagnostic.register),
                    |word| format!("a{word}")
                ),
                diagnostic.usage.sink,
                diagnostic.usage.precision
            )
            .map_err(io_error)?;
        }
        writeln!(
            out,
            "{} functions ({} partial{}, {} blocked), {} gaps, {} observations ({} unresolved, {} indexed)",
            summary.functions,
            summary.partial_functions,
            crate::partial::human(&summary.partial_causes),
            summary.blocked_functions,
            summary.gaps,
            summary.observations,
            summary.unresolved_addresses,
            summary.indexed_addresses
        )
        .map_err(io_error)?;
    }
    sink.write_all(&out)
        .and_then(|()| sink.flush())
        .map_err(io_error)?;
    Ok(
        if summary.signature_conflicts.is_empty() && summary.signature_audit_incomplete.is_empty() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        },
    )
}

/// Analyze the inputs in this process and print the argument registers at
/// every call site of a function `symbols` names.
fn call_arguments(
    inputs: Vec<Given>,
    named: &[app::names::Named],
    symbols: Vec<String>,
    assumptions: app::library::Assumptions<'_>,
    limits: InProcessOptions,
    files: &mut impl Files,
    answer: Answer<'_, impl Write>,
) -> Result<ExitCode> {
    let Answer { format, sink } = answer;
    let executables = inputs
        .iter()
        .map(|input| {
            files
                .read(&input.path)
                .map(|bytes| app::in_process::Executable::reading(bytes, input.undeclared.clone()))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut control = limits.control();
    app::names::refuse_absent(&executables, named, &mut control)?;
    let mut callers = Vec::new();
    let mut blocked = Vec::new();
    let app::library::QuerySummary {
        limited,
        partial,
        partial_causes,
        gaps,
        ..
    } = app::library::call_arguments(
        &executables,
        assumptions,
        &symbols,
        &app::sets::Riscv,
        &mut control,
        &mut |result, _| {
            match result {
                app::library::FunctionResult::Matched(function) => callers.push(function.clone()),
                app::library::FunctionResult::Blocked { function, .. } => {
                    blocked.push(function.clone())
                }
            }
            Ok(())
        },
    )?;
    let mut out = std::io::BufWriter::new(sink);
    match format {
        Format::Json => {
            let document = crate::wire::CallArgumentsDocument {
                schema: crate::wire::CALL_ARGUMENTS_SCHEMA,
                analysis_resources: limits.resources(&control, limited),
                inputs: inputs
                    .iter()
                    .zip(&executables)
                    .map(|(input, executable)| crate::wire::RegisterAccessInput {
                        role: input.role.clone(),
                        sha256: executable.id().clone(),
                    })
                    .collect(),
                abi: assumptions.abi,
                call_summaries: assumptions.call_summaries,
                pointer_chains: assumptions.pointer_chains,
                read_only: assumptions.read_only.to_vec(),
                symbols,
                callers,
                blocked,
                partial,
                partial_causes,
                gaps,
            };
            serde_json::to_writer(&mut out, &document).map_err(json_error)?;
            writeln!(out).map_err(io_error)?;
        }
        Format::Human => {
            let mut count = 0;
            for caller in &callers {
                let name = caller
                    .function
                    .name
                    .as_deref()
                    .map(String::from_utf8_lossy)
                    .unwrap_or_default();
                for site in &caller.sites {
                    count += 1;
                    let arguments = if site.arguments.is_empty() {
                        String::from("no register state")
                    } else {
                        site.arguments
                            .iter()
                            .enumerate()
                            .map(|(index, value)| {
                                format!("a{index}={}", crate::call_arguments::human(value))
                            })
                            .collect::<Vec<_>>()
                            .join(", ")
                    };
                    writeln!(
                        out,
                        "{name} (input {}) +{:x}: {} {}({arguments}){}{}",
                        caller.function.input,
                        site.offset,
                        crate::references::kind_human(site.kind),
                        String::from_utf8_lossy(&site.target),
                        destination_human(site.destination.as_ref()),
                        alternatives_human(site.alternatives),
                    )
                    .map_err(io_error)?;
                }
            }
            writeln!(
                out,
                "{count} call sites in {} functions; {partial} partial{}, {} blocked, {gaps} gaps",
                callers.len(),
                crate::partial::human(&partial_causes),
                blocked.len(),
            )
            .map_err(io_error)?;
        }
    }
    out.flush().map_err(io_error)?;
    Ok(ExitCode::SUCCESS)
}

/// The parameter `parameter-origins` follows.
struct Question {
    symbol: String,
    parameter: u8,
    stores: bool,
}

/// Analyze the libraries `inputs` name in this process and print every
/// origin of one parameter of one function.
fn parameter_origins(
    inputs: Vec<Given>,
    named: &[app::names::Named],
    question: Question,
    assumptions: app::library::Assumptions<'_>,
    limits: InProcessOptions,
    files: &mut impl Files,
    answer: Answer<'_, impl Write>,
) -> Result<ExitCode> {
    let Answer { format, sink } = answer;
    let Question {
        symbol,
        parameter,
        stores: with_stores,
    } = question;
    let executables = inputs
        .iter()
        .map(|input| {
            files
                .read(&input.path)
                .map(|bytes| app::in_process::Executable::reading(bytes, input.undeclared.clone()))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut control = limits.control();
    app::names::refuse_absent(&executables, named, &mut control)?;
    let app::library::ParameterOrigins {
        analysis,
        origins,
        shared,
        stores,
        blocked,
        scan,
        declarations,
    } = app::library::parameter_origins(
        &executables,
        assumptions,
        &app::library::ParameterQuestion {
            symbol: &symbol,
            parameter,
            stores: with_stores,
        },
        &app::sets::Riscv,
        &mut control,
    )?;
    let mut out = std::io::BufWriter::new(sink);
    match format {
        Format::Json => {
            let document = crate::wire::ParameterOriginsDocument {
                schema: crate::wire::PARAMETER_ORIGINS_SCHEMA,
                analysis_resources: limits.resources(&control, analysis.limited),
                inputs: inputs
                    .iter()
                    .zip(&executables)
                    .map(|(input, executable)| crate::wire::RegisterAccessInput {
                        role: input.role.clone(),
                        sha256: executable.id().clone(),
                    })
                    .collect(),
                abi: assumptions.abi,
                call_summaries: assumptions.call_summaries,
                pointer_chains: assumptions.pointer_chains,
                read_only: assumptions.read_only.to_vec(),
                declarations,
                symbol,
                parameter,
                origins,
                shared,
                stores,
                blocked,
                partial: analysis.partial,
                partial_causes: analysis.partial_causes,
                gaps: analysis.gaps,
                scan,
            };
            serde_json::to_writer(&mut out, &document).map_err(json_error)?;
            writeln!(out).map_err(io_error)?;
        }
        Format::Human => {
            for origin in &origins {
                writeln!(out, "{}", crate::parameter_origins::human(origin)).map_err(io_error)?;
            }
            for store in stores.iter().flatten() {
                writeln!(out, "{}", crate::parameter_origins::store_human(store))
                    .map_err(io_error)?;
            }
            for name in &shared {
                writeln!(out, "{}", crate::parameter_origins::shared_human(name))
                    .map_err(io_error)?;
            }
            for (position, checked) in declarations.iter().enumerate() {
                // The caller's list as the records name it.
                let index = DeclarationIndex::of_position(position).ok_or_else(|| {
                    Error::new(
                        ErrorCode::InvalidRequest,
                        "more declarations than a record can name",
                    )
                })?;
                writeln!(
                    out,
                    "{}",
                    crate::parameter_origins::declaration_human(index, checked)
                )
                .map_err(io_error)?;
            }
            writeln!(
                out,
                "{} origins of {symbol} a{parameter}; {} partial{}, {} blocked, {} gaps",
                origins.len(),
                analysis.partial,
                crate::partial::human(&analysis.partial_causes),
                blocked.len(),
                analysis.gaps,
            )
            .map_err(io_error)?;
        }
    }
    out.flush().map_err(io_error)?;
    Ok(ExitCode::SUCCESS)
}

/// Analyze the libraries `inputs` name in this process and print every
/// reference their functions make to a symbol `symbols` names.
fn callers(
    inputs: Vec<Given>,
    named: &[app::names::Named],
    symbols: Vec<String>,
    assumptions: app::library::Assumptions<'_>,
    limits: InProcessOptions,
    files: &mut impl Files,
    answer: Answer<'_, impl Write>,
) -> Result<ExitCode> {
    let Answer { format, sink } = answer;
    let executables = inputs
        .iter()
        .map(|input| {
            files
                .read(&input.path)
                .map(|bytes| app::in_process::Executable::reading(bytes, input.undeclared.clone()))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut control = limits.control();
    app::names::refuse_absent(&executables, named, &mut control)?;
    let mut callers = Vec::new();
    let mut blocked = Vec::new();
    let mut stored = Vec::new();
    let summary = app::library::callers(
        &executables,
        assumptions,
        &symbols,
        &app::sets::Riscv,
        &mut control,
        &mut |result, _| {
            match result {
                app::library::CallerResult::Function(app::library::FunctionResult::Matched(
                    function,
                )) => callers.push(function.clone()),
                app::library::CallerResult::Function(app::library::FunctionResult::Blocked {
                    function,
                    ..
                }) => blocked.push(function.clone()),
                app::library::CallerResult::Stored(reference) => stored.push(reference.clone()),
            }
            Ok(())
        },
    )?;
    let app::library::QuerySummary {
        functions,
        partial,
        partial_causes,
        gaps,
        ..
    } = summary.analysis;
    let scan = summary.scan;
    let mut out = std::io::BufWriter::new(sink);
    match format {
        Format::Json => {
            let document = crate::wire::CallersDocument {
                schema: crate::wire::CALLERS_SCHEMA,
                analysis_resources: limits.resources(&control, summary.analysis.limited.clone()),
                inputs: inputs
                    .iter()
                    .zip(&executables)
                    .map(|(input, executable)| crate::wire::RegisterAccessInput {
                        role: input.role.clone(),
                        sha256: executable.id().clone(),
                    })
                    .collect(),
                abi: assumptions.abi,
                call_summaries: assumptions.call_summaries,
                pointer_chains: assumptions.pointer_chains,
                read_only: assumptions.read_only.to_vec(),
                symbols,
                callers,
                stored,
                scan,
                functions,
                partial,
                partial_causes,
                blocked,
                gaps,
            };
            serde_json::to_writer(&mut out, &document).map_err(json_error)?;
            writeln!(out).map_err(io_error)?;
        }
        Format::Human => {
            for caller in &callers {
                let name = caller
                    .function
                    .name
                    .as_deref()
                    .map(String::from_utf8_lossy)
                    .unwrap_or_default();
                for reference in &caller.references {
                    writeln!(
                        out,
                        "{name} (input {}) +{:x}: {}{} {}{}{}",
                        caller.function.input,
                        reference.offset,
                        crate::references::kind_human(reference.kind),
                        reference
                            .relocation_kind
                            .map(|kind| format!(" {kind:?}"))
                            .unwrap_or_default(),
                        String::from_utf8_lossy(&reference.target),
                        destination_human(reference.destination.as_ref()),
                        alternatives_human(reference.alternatives),
                    )
                    .map_err(io_error)?;
                }
            }
            writeln!(
                out,
                "stored: candidates for indirect calls, not proven calls"
            )
            .map_err(io_error)?;
            for reference in &stored {
                use app::references::Stored;
                match reference {
                    Stored::StoredWord { input, section, section_name, address, owners, destination } => {
                        let owners = owners.iter().map(|owner| String::from_utf8_lossy(owner.name.as_deref().unwrap_or_default())).collect::<Vec<_>>().join(", ");
                        writeln!(out, "stored-word (input {input}) section {section} {} {address:#x} owner [{}]: {}{}",
                            String::from_utf8_lossy(section_name.as_deref().unwrap_or_default()), owners,
                            String::from_utf8_lossy(&destination.name), destination_human(Some(destination)))
                    }
                    Stored::Materialized { function, offset, register, destination } => {
                        writeln!(out, "materialized {} (input {}) +{offset:x} x{register}: {}{}",
                            String::from_utf8_lossy(function.name.as_deref().unwrap_or_default()), function.input,
                            String::from_utf8_lossy(&destination.name), destination_human(Some(destination)))
                    }
                }.map_err(io_error)?;
            }
            writeln!(out, "scanned {} sections, {} words; {} NOBITS sections without captured words; {} incomplete inventories", scan.sections, scan.words, scan.nobits_sections, scan.incomplete_inventories).map_err(io_error)?;
            writeln!(
                out,
                "{} functions reference the symbols; {functions} analyzed, {partial} partial{}, {} blocked; {gaps} gaps",
                callers.len(),
                crate::partial::human(&partial_causes),
                blocked.len()
            )
            .map_err(io_error)?;
        }
    }
    out.flush().map_err(io_error)?;
    Ok(ExitCode::SUCCESS)
}

fn destination_human(target: Option<&app::references::Target>) -> String {
    target
        .map(|target| format!(" (target input {}, {:#x})", target.input, target.address))
        .unwrap_or_default()
}

fn alternatives_human(count: Option<usize>) -> String {
    count
        .map(|count| format!(" (one of {count} targets)"))
        .unwrap_or_default()
}

#[cfg(test)]
mod cli_tests {
    use super::*;
    use clap::CommandFactory as _;

    #[test]
    fn a_malformed_binding_is_refused_by_the_grammar_with_its_reason() {
        for (value, reason) in [
            ("image.elf", "expected ROLE=PATH"),
            ("image=", "input path is empty"),
        ] {
            let Err(error) =
                Cli::<PathBinding>::try_parse_from(["blobray", "symbols", "--input", value])
            else {
                panic!("{value} parsed")
            };
            assert_eq!(error.kind(), clap::error::ErrorKind::ValueValidation);
            let text = error.to_string();
            assert!(
                text.contains(&format!(
                    "invalid value '{value}' for '--input <ROLE=PATH>': {reason}"
                )),
                "{value}: {text}"
            );
        }
        let Ok(cli) =
            Cli::<PathBinding>::try_parse_from(["blobray", "symbols", "--input", "image=a=b.elf"])
        else {
            panic!("a path with `=` parsed")
        };
        let Command::Symbols { inputs, .. } = cli.command else {
            panic!("symbols command")
        };
        assert_eq!(
            inputs,
            [PathBinding {
                role: "image".into(),
                path: "a=b.elf".into()
            }]
        );
    }

    #[test]
    fn grammar_and_successful_format_are_owned_by_clap() {
        Cli::<PathBinding>::command().debug_assert();
        let cli = Cli::<PathBinding>::try_parse_from([
            "blobray",
            "--format=json",
            "register-accesses",
            "--input",
            "library=a.elf",
        ])
        .unwrap();
        assert!(matches!(cli.format, Format::Json));
    }

    #[test]
    fn cli_flags_are_the_effective_resource_limits() {
        let cli = Cli::<PathBinding>::try_parse_from([
            "blobray",
            "symbols",
            "--input",
            "library=a.elf",
            "--max-work-units",
            "12345",
        ])
        .expect("resource flags");
        let Command::Symbols { limits, .. } = cli.command else {
            panic!("symbols command")
        };
        let resources = limits.resources(&limits.control(), AnalysisLimited::default());
        assert_eq!(resources.profile, "blobray-cli");
        let cli = Cli::<PathBinding>::try_parse_from([
            "blobray",
            "symbols",
            "--input",
            "library=a.elf",
            "--analysis-profile",
            "a-caller",
        ])
        .expect("profile");
        let Command::Symbols { limits, .. } = cli.command else {
            panic!("symbols command")
        };
        let report = limits.resources(&limits.control(), AnalysisLimited::default());
        assert_eq!(report.profile, "a-caller");
        assert_eq!(
            report.limits.operation,
            OperationLimits {
                work_units: WORK_UNITS
            }
        );
        assert_eq!(
            resources.limits.operation,
            OperationLimits { work_units: 12345 }
        );
    }

    #[test]
    fn parse_errors_keep_json_even_past_the_first_invalid_argument() {
        for args in [
            vec!["blobray", "unknown", "--format=json"],
            vec!["blobray", "--format=json", "unknown"],
            vec!["blobray", "register-accesses", "--bad", "--format=json"],
            vec!["blobray", "register-accesses", "--format=json", "--bad"],
            vec!["blobray", "unknown", "--format", "json"],
        ] {
            let args: Vec<OsString> = args.into_iter().map(Into::into).collect();
            let error = Cli::<PathBinding>::try_parse_from(&args)
                .err()
                .expect("invalid invocation");
            let json = parse_error_json(&args, &error).expect("JSON error");
            let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed["schema"], 1);
            assert_eq!(
                parsed["error"],
                serde_json::to_value(invalid(&error.to_string())).unwrap()
            );
            assert_eq!(error.exit_code(), 2);
        }
        let error = Cli::<PathBinding>::try_parse_from(["blobray", "unknown"])
            .err()
            .unwrap();
        assert!(parse_error_json(&["blobray".into(), "unknown".into()], &error).is_none());
    }

    #[test]
    fn a_field_width_is_a_load_or_store_width() {
        let parse = |width: &str| {
            Cli::<PathBinding>::try_parse_from([
                "blobray",
                "field-accesses",
                "--input",
                "library=a.elf",
                "--offset",
                "8",
                "--width",
                width,
            ])
        };
        for width in ["1", "2", "4"] {
            let Command::FieldAccesses { width: parsed, .. } = parse(width).expect(width).command
            else {
                panic!("field-accesses");
            };
            assert_eq!(parsed.map(|parsed| parsed.bytes()), width.parse().ok());
        }
        for width in ["0", "3", "8"] {
            let error = parse(width).err().expect(width);
            assert_eq!(error.exit_code(), 2);
            assert!(error.to_string().contains("1, 2 or 4"), "{error}");
        }
    }

    #[test]
    fn a_string_has_at_least_one_byte() {
        let parse = |minimum: &str| {
            Cli::<PathBinding>::try_parse_from([
                "blobray",
                "strings",
                "--input",
                "library=a.elf",
                "--min-length",
                minimum,
            ])
        };
        let error = parse("0").err().expect("zero");
        assert_eq!(error.exit_code(), 2);
        let Command::Strings { min_length, .. } = parse("1").expect("one").command else {
            panic!("strings");
        };
        assert_eq!(min_length.get(), 1);
    }

    /// An object of two functions, `first` and `second`, each loading the
    /// word at 0x6000_0000.
    fn two_loads() -> app::in_process::Executable {
        use object::write::{Symbol, SymbolSection};
        let mut object = object::write::Object::new(
            object::BinaryFormat::Elf,
            object::Architecture::Riscv32,
            object::Endianness::Little,
        );
        // lui a0, 0x60000; lw a1, 0(a0); ret
        let code: Vec<u8> = [0x6000_0537_u32, 0x0005_2583, 0x0000_8067]
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
        for name in ["first", "second"] {
            let section = object.add_section(
                Vec::new(),
                format!(".text.{name}").into_bytes(),
                object::SectionKind::Text,
            );
            object.append_section_data(section, &code, 4);
            object.add_symbol(Symbol {
                name: name.as_bytes().to_vec(),
                value: 0,
                size: code.len() as u64,
                kind: object::SymbolKind::Text,
                scope: object::SymbolScope::Linkage,
                weak: false,
                section: SymbolSection::Section(section),
                flags: object::SymbolFlags::None,
            });
        }
        // It declares no architecture: it is read as declaring every name
        // the decoder decodes.
        app::in_process::Executable::reading(
            object.write().unwrap(),
            app::sets::undeclared(Some("rv32imafc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp"))
                .expect("an RV32I string"),
        )
    }

    /// The `register-accesses` document over [`two_loads`] with a budget of
    /// `work` units, in `format`, and what reached the sink.
    fn accesses(work: u64, format: Format) -> (Result<ExitCode>, Vec<u8>) {
        let cli = Cli::<PathBinding>::try_parse_from([
            "blobray",
            "register-accesses",
            "--input",
            "library=a.elf",
            "--max-work-units",
            &work.to_string(),
        ])
        .unwrap();
        let Command::RegisterAccesses {
            assumptions,
            limits,
            ..
        } = cli.command
        else {
            panic!("register-accesses");
        };
        let mut sink = Vec::new();
        let result = register_accesses_document(
            &["library"],
            &[two_loads()],
            RegisterQuery {
                named: &[],
                ranges: Vec::new(),
                filter: app::access_groups::AccessFilter::default(),
                group_by: None,
            },
            assumptions.analysis().expect("the assumptions"),
            &limits,
            Answer {
                format,
                sink: &mut sink,
            },
        );
        (result, sink)
    }

    #[test]
    fn a_run_that_fails_after_its_first_record_writes_nothing() {
        let (result, document) = accesses(WORK_UNITS, Format::Json);
        result.expect("the whole analysis");
        let parsed: serde_json::Value = serde_json::from_slice(&document).unwrap();
        assert_eq!(parsed["records"].as_array().map(Vec::len), Some(2));
        // The smallest budget the whole run fits in, then one unit less.
        let (mut low, mut high) = (0, WORK_UNITS);
        while high - low > 1 {
            let middle = low + (high - low) / 2;
            if accesses(middle, Format::Json).0.is_ok() {
                high = middle;
            } else {
                low = middle;
            }
        }
        // Under that budget the analysis gives its first record before it
        // stops.
        let mut records = 0;
        let error = app::library::register_accesses(
            &[two_loads()],
            app::library::Assumptions::default(),
            &[],
            &app::sets::Riscv,
            &mut oer_tools_analysis_riscv_model::Work::new(low),
            &mut |_, _| {
                records += 1;
                Ok(())
            },
        )
        .expect_err("one unit short");
        assert_eq!(error.code, ErrorCode::ResourceLimited);
        assert!(records >= 1, "a record precedes the failure");
        for format in [Format::Json, Format::Human] {
            let (result, document) = accesses(low, format);
            assert_eq!(
                result.err().map(|error| error.code),
                Some(ErrorCode::ResourceLimited)
            );
            assert!(
                document.is_empty(),
                "{}",
                String::from_utf8_lossy(&document)
            );
        }
    }

    #[test]
    fn an_absent_name_is_refused_by_each_command_that_takes_one() {
        let refuse = |args: &[&str]| {
            let mut argv = vec!["blobray"];
            argv.extend_from_slice(args);
            argv.extend_from_slice(&["--input", "library=a.elf"]);
            let named = Cli::<PathBinding>::try_parse_from(argv)
                .unwrap()
                .command
                .named();
            app::names::refuse_absent(&[two_loads()], &named, &mut Work::new(u64::MAX))
        };
        for (present, absent, option) in [
            (
                &["register-accesses", "--function", "first"][..],
                &["register-accesses", "--function", "absent"][..],
                "--function absent",
            ),
            (
                &[
                    "register-accesses",
                    "--function",
                    "first",
                    "--analyze-named",
                ],
                &[
                    "register-accesses",
                    "--function",
                    "absent",
                    "--analyze-named",
                ],
                "--function absent",
            ),
            (
                &["register-accesses", "--call-results", "second"],
                &["register-accesses", "--call-results", "absent"],
                "--call-results absent",
            ),
            (
                &["function-records", "--function", "second"],
                &["function-records", "--function", "absent"],
                "--function absent",
            ),
            (
                &["callers", "--symbol", "first"],
                &["callers", "--symbol", "absent"],
                "--symbol absent",
            ),
            (
                &["call-arguments", "--symbol", "second"],
                &["call-arguments", "--symbol", "absent"],
                "--symbol absent",
            ),
        ] {
            refuse(present).expect("a held name");
            let error = refuse(absent).expect_err(option);
            assert_eq!(error.code, ErrorCode::NotFound);
            assert!(error.message.starts_with(option), "{}", error.message);
        }
    }

    #[test]
    fn each_failure_class_has_its_exit_status() {
        for (code, status) in [
            (ErrorCode::InvalidRequest, 1),
            (ErrorCode::NotFound, 1),
            (ErrorCode::Incompatible, 1),
            (ErrorCode::Unavailable, 1),
            (ErrorCode::NeedsExtent, 1),
            (ErrorCode::Conflict, 1),
            (ErrorCode::Integrity, 3),
            (ErrorCode::Io, 3),
            (ErrorCode::DiskFull, 3),
            (ErrorCode::ResourceLimited, 4),
            (ErrorCode::Invariant, 70),
        ] {
            assert_eq!(exit_status(code), status, "{code:?}");
        }
    }
}
