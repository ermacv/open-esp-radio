//! Command-line adapter for Blobray operations that run in this process.
#![expect(
    clippy::use_debug,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::print_stdout,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::print_stderr,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    let_underscore_drop,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::cast_possible_truncation,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::cast_sign_loss,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::let_underscore_must_use,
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
        clippy::allow_attributes,
        clippy::allow_attributes_without_reason,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
#![expect(
    clippy::arithmetic_side_effects,
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "host tool: the ban covers the code an image reaches"
)]

use clap::{Parser, Subcommand, ValueEnum};
use oer_tools_analysis_blobray_application as app;
use oer_tools_analysis_riscv_model::{
    AnalysisLimited, AnalysisProfile, AnalysisResources, AnalysisUsage, CallAbi, Error, ErrorCode,
    LimitReason, OperationLimits, ReadOnlyWindow, Result,
};
use std::io::Write;
use std::{ffi::OsString, path::PathBuf, process::ExitCode};
mod chip_facts;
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
    /// stay symbolic, so the analysis takes more working memory.
    #[arg(long)]
    pointer_chains: bool,
}

impl Assumptions {
    fn analysis(&self) -> app::library::Assumptions<'_> {
        app::library::Assumptions {
            functions: &[],
            symbolic_stores: false,
            pointer_chains: self.pointer_chains,
            abi: self.abi.map(|AbiArg::RiscvInteger| CallAbi::RiscvInteger),
            call_summaries: self.call_summaries,
            signatures: self.signatures.as_ref(),
            call_results: &[],
            read_only: &self.read_only,
        }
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
struct Cli {
    #[arg(long, global = true, value_enum, default_value = "human")]
    format: Format,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Analyze every function of captured libraries in this process and report
    /// the memory addresses they access, with blocked functions and gaps.
    RegisterAccesses {
        /// Repeat ROLE=PATH or ROLE=pin:CHIP/ID; a function names its input by position.
        #[arg(long = "input", required = true, value_name = "ROLE=PATH")]
        inputs: Vec<OsString>,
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
        /// Repeat ROLE=PATH or ROLE=pin:CHIP/ID; a function names its input by position.
        #[arg(long = "input", required = true, value_name = "ROLE=PATH")]
        inputs: Vec<OsString>,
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
        /// Repeat ROLE=PATH or ROLE=pin:CHIP/ID; a function names its input by position.
        #[arg(long = "input", required = true, value_name = "ROLE=PATH")]
        inputs: Vec<OsString>,
        /// The field's byte displacement from its pointer or root.
        #[arg(long, allow_negative_numbers = true)]
        offset: i64,
        /// Only accesses of this many bytes: 1, 2 or 4.
        #[arg(long, value_parser = parse_width)]
        width: Option<u8>,
        #[command(flatten)]
        assumptions: Assumptions,
        #[command(flatten)]
        limits: InProcessOptions,
    },
    /// Analyze every function of captured libraries in this process and report
    /// references through relocations, resolved transfers and stored-address
    /// candidates for the named functions.
    Callers {
        /// Repeat ROLE=PATH or ROLE=pin:CHIP/ID; a function names its input by position.
        #[arg(long = "input", required = true, value_name = "ROLE=PATH")]
        inputs: Vec<OsString>,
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
        /// The old build: repeat ROLE=PATH or ROLE=pin:CHIP/ID.
        #[arg(long = "old", required = true, value_name = "ROLE=PATH")]
        old: Vec<OsString>,
        /// The new build: repeat ROLE=PATH.
        #[arg(long = "new", required = true, value_name = "ROLE=PATH")]
        new: Vec<OsString>,
        /// START:LENGTH MMIO window; repeat for several.
        #[arg(long = "range", required = true, value_parser = parse_range)]
        ranges: Vec<oer_tools_analysis_blobray_domain::ImageRegion>,
        #[command(flatten)]
        assumptions: Assumptions,
        #[command(flatten)]
        limits: InProcessOptions,
    },
    /// List the defined function and data symbols of captured inputs with
    /// member, section, address, size and their `ROLE[member]::name` citation.
    Symbols {
        /// Repeat ROLE=PATH or ROLE=pin:CHIP/ID; use the pinned artifact id as ROLE to print the
        /// citation form provenance checks use.
        #[arg(long = "input", required = true, value_name = "ROLE=PATH")]
        inputs: Vec<OsString>,
        /// A substring of the name, or a whole-name pattern with `*`.
        #[arg(long = "match", value_name = "PATTERN")]
        pattern: Option<String>,
        #[command(flatten)]
        limits: InProcessOptions,
    },
    /// List the NUL-terminated text in the read-only data sections of
    /// captured inputs, with member, section and offset.
    Strings {
        /// Repeat ROLE=PATH or ROLE=pin:CHIP/ID; a string names its input by position.
        #[arg(long = "input", required = true, value_name = "ROLE=PATH")]
        inputs: Vec<OsString>,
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
        /// Repeat ROLE=PATH or ROLE=pin:CHIP/ID; a function names its input by position.
        #[arg(long = "input", required = true, value_name = "ROLE=PATH")]
        inputs: Vec<OsString>,
        /// A called function's name; repeat for several.
        #[arg(long = "symbol", required = true, value_name = "NAME")]
        symbols: Vec<String>,
        #[command(flatten)]
        assumptions: Assumptions,
        #[command(flatten)]
        limits: InProcessOptions,
    },
}

impl Command {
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
            Command::FieldAccesses { .. }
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

const MIB: u64 = 1024 * 1024;

/// Cooperative limits of an operation that runs in this process.
#[derive(clap::Args)]
struct InProcessOptions {
    /// Resource profile; explicit limit flags override its defaults.
    #[arg(long, default_value = "blobray-cli", value_parser = parse_analysis_profile)]
    analysis_profile: AnalysisProfile,
    #[arg(long)]
    working_memory_mib: Option<u64>,
    /// Wall-clock limit of the operation; one whose milliseconds or whose
    /// deadline the clock cannot represent is refused.
    #[arg(long, value_parser = parse_timeout)]
    timeout_secs: Option<Timeout>,
    #[arg(long)]
    max_work_units: Option<u64>,
}

/// A `--timeout-secs` value whose milliseconds fit the resource report.
#[derive(Clone, Copy)]
struct Timeout {
    duration: std::time::Duration,
    ms: u64,
}

fn parse_timeout(text: &str) -> std::result::Result<Timeout, String> {
    let secs: u64 = text.parse().map_err(|error| format!("{error}"))?;
    let ms = secs
        .checked_mul(1000)
        .ok_or_else(|| format!("{secs} seconds exceed the milliseconds the report holds"))?;
    Ok(Timeout {
        duration: std::time::Duration::from_secs(secs),
        ms,
    })
}

fn parse_width(text: &str) -> std::result::Result<u8, String> {
    let width: u8 = text.parse().map_err(|error| format!("{error}"))?;
    if oer_tools_analysis_riscv_model::ACCESS_WIDTHS.contains(&width) {
        Ok(width)
    } else {
        Err(format!("{width}: a load or store moves 1, 2 or 4 bytes"))
    }
}

fn parse_analysis_profile(name: &str) -> std::result::Result<AnalysisProfile, String> {
    [
        AnalysisProfile::BlobrayCli,
        AnalysisProfile::SignatureCorpus,
        AnalysisProfile::RegisterInventory,
    ]
    .into_iter()
    .find(|profile| profile.name() == name)
    .ok_or_else(|| "expected blobray-cli, signature-corpus or register-inventory".into())
}

impl InProcessOptions {
    fn work_units(&self) -> u64 {
        self.max_work_units
            .unwrap_or(self.analysis_profile.limits().work_units)
    }
    fn timeout(&self) -> Timeout {
        self.timeout_secs.unwrap_or_else(|| {
            let ms = self.analysis_profile.limits().timeout_ms;
            Timeout {
                duration: std::time::Duration::from_millis(ms),
                ms,
            }
        })
    }
    fn resources(
        &self,
        memory: &oer_tools_analysis_riscv_model::WorkingMemory,
        control: &app::in_process::Limits<impl oer_portable_clock::Clock>,
        limited: AnalysisLimited,
    ) -> Result<AnalysisResources> {
        Ok(AnalysisResources::new(
            self.analysis_profile,
            OperationLimits {
                work_units: self.work_units(),
                working_memory_bytes: memory.observation().limit_bytes,
                timeout_ms: self.timeout().ms,
            },
            AnalysisUsage {
                work_units: control.used(),
                peak_admitted_bytes: memory.peak(),
            },
            limited,
        ))
    }
    fn memory(&self) -> Result<oer_tools_analysis_riscv_model::WorkingMemory> {
        oer_tools_analysis_riscv_model::WorkingMemory::new(
            self.working_memory_mib
                .unwrap_or(self.analysis_profile.limits().working_memory_bytes / MIB)
                .checked_mul(MIB)
                .ok_or_else(|| invalid("working memory limit overflow"))?,
        )
    }
    /// The operation's limits on `clock`, its deadline counted from now; a
    /// deadline the clock cannot represent is refused naming
    /// `--timeout-secs`.
    fn control<C: oer_portable_clock::Clock>(
        &self,
        clock: C,
    ) -> Result<app::in_process::Limits<C>> {
        let timeout = self.timeout().duration;
        let deadline = clock
            .deadline_after(oer_tools_os_clock::span(timeout))
            .map_err(|oer_portable_clock::TimeOverflow| {
                invalid(&format!(
                    "--timeout-secs {}: the clock cannot represent a deadline that far ahead",
                    timeout.as_secs()
                ))
            })?;
        Ok(app::in_process::Limits::new(
            self.work_units(),
            clock,
            deadline,
        ))
    }
}

fn main() -> oer_tools_os_process::stub::Role<ExitCode> {
    oer_tools_os_process::route(blobray)
}

/// The tool, with the parent of the programs it starts.
fn blobray(parent: oer_tools_os_process::Parent) -> ExitCode {
    let args: Vec<_> = std::env::args_os().collect();
    if args.len() == 2 && args[1] == command_tree::REQUEST {
        print!("{}", command_tree::json());
        return ExitCode::SUCCESS;
    }
    let cli = match Cli::try_parse_from(&args) {
        Ok(cli) => cli,
        Err(error) => {
            if let Some(json) = parse_error_json(&args, &error) {
                eprintln!("{json}");
            } else {
                let _ = error.print();
            }
            return ExitCode::from(error.exit_code() as u8);
        }
    };
    match run(
        cli.command,
        &mut HostInputs { parent },
        Answer {
            clock: oer_tools_os_clock::HostClock::new(),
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
/// I/O error produces), 4 a spent work or memory budget, 5 a passed
/// deadline, 70 a fault of the tool itself. Clap's usage errors are 2.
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
        ErrorCode::TimedOut => 5,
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

/// How a command answers: its deadline counted on `clock`, its answer
/// written to `sink` in `format`.
struct Answer<'a, C, W> {
    clock: C,
    format: Format,
    sink: &'a mut W,
}

/// The command's body over the inputs `files` gives, answered as `answer`
/// says.
fn run(
    command: Command,
    files: &mut impl Inputs,
    answer: Answer<'_, impl oer_portable_clock::Clock, impl Write>,
) -> Result<ExitCode> {
    let Answer {
        clock,
        format,
        sink,
    } = answer;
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
                parse_inputs(files, inputs)?,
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
                    ..assumptions.analysis()
                },
                limits,
                files,
                Answer {
                    clock,
                    format,
                    sink,
                },
            )
        }
        Command::FunctionRecords {
            inputs,
            functions,
            assumptions,
            limits,
        } => function_records(
            parse_inputs(files, inputs)?,
            &named,
            functions,
            assumptions.analysis(),
            limits,
            files,
            Answer {
                clock,
                format,
                sink,
            },
        ),
        Command::FieldAccesses {
            inputs,
            offset,
            width,
            assumptions,
            limits,
        } => field_accesses(
            parse_inputs(files, inputs)?,
            offset,
            width,
            assumptions.analysis(),
            limits,
            files,
            Answer {
                clock,
                format,
                sink,
            },
        ),
        Command::Callers {
            inputs,
            symbols,
            assumptions,
            limits,
        } => callers(
            parse_inputs(files, inputs)?,
            &named,
            symbols,
            assumptions.analysis(),
            limits,
            files,
            Answer {
                clock,
                format,
                sink,
            },
        ),
        Command::CallArguments {
            inputs,
            symbols,
            assumptions,
            limits,
        } => call_arguments(
            parse_inputs(files, inputs)?,
            &named,
            symbols,
            assumptions.analysis(),
            limits,
            files,
            Answer {
                clock,
                format,
                sink,
            },
        ),
        Command::MmioDiff {
            old,
            new,
            ranges,
            assumptions,
            limits,
        } => mmio_diff(
            parse_inputs(files, old)?,
            parse_inputs(files, new)?,
            ranges,
            assumptions.analysis(),
            limits,
            files,
            Answer {
                clock,
                format,
                sink,
            },
        ),
        Command::Symbols {
            inputs,
            pattern,
            limits,
        } => symbols(
            parse_inputs(files, inputs)?,
            pattern,
            limits,
            files,
            Answer {
                clock,
                format,
                sink,
            },
        ),
        Command::Strings {
            inputs,
            object,
            min_length,
            limits,
        } => strings(
            parse_inputs(files, inputs)?,
            object,
            min_length,
            limits,
            files,
            Answer {
                clock,
                format,
                sink,
            },
        ),
    }
}

/// Analyze the libraries `inputs` name in this process and print every
/// access of the field at `offset` (of `width` bytes, when given).
fn field_accesses(
    inputs: Vec<Input>,
    offset: i64,
    width: Option<u8>,
    assumptions: app::library::Assumptions<'_>,
    limits: InProcessOptions,
    files: &mut impl Inputs,
    answer: Answer<'_, impl oer_portable_clock::Clock, impl Write>,
) -> Result<ExitCode> {
    let Answer {
        clock,
        format,
        sink,
    } = answer;
    let executables = inputs
        .iter()
        .map(|input| {
            files
                .read(&input.path)
                .map(app::in_process::Executable::new)
        })
        .collect::<Result<Vec<_>>>()?;
    let memory = limits.memory()?;
    let mut control = limits.control(clock)?;
    let mut functions = Vec::new();
    let mut blocked = Vec::new();
    let summary = app::library::field_accesses(
        &executables,
        assumptions,
        offset,
        width,
        &oer_tools_analysis_riscv_lift::RiscvDecoder,
        &memory,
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
            let document = oer_tools_analysis_cli::wire::FieldAccessesDocument {
                schema: oer_tools_analysis_cli::wire::FIELD_ACCESSES_SCHEMA,
                analysis_resources: limits.resources(&memory, &control, limited)?,
                inputs: inputs
                    .iter()
                    .zip(&executables)
                    .map(
                        |(input, executable)| oer_tools_analysis_cli::wire::RegisterAccessInput {
                            role: input.role.clone(),
                            sha256: executable.id().clone(),
                        },
                    )
                    .collect(),
                abi: assumptions.abi,
                call_summaries: assumptions.call_summaries,
                pointer_chains: assumptions.pointer_chains,
                read_only: assumptions.read_only.to_vec(),
                offset,
                width,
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
                oer_tools_analysis_cli::partial::human(&partial_causes),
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
    inputs: Vec<Input>,
    named: &[app::names::Named],
    names: Vec<String>,
    assumptions: app::library::Assumptions<'_>,
    limits: InProcessOptions,
    files: &mut impl Inputs,
    answer: Answer<'_, impl oer_portable_clock::Clock, impl Write>,
) -> Result<ExitCode> {
    let Answer {
        clock,
        format,
        sink,
    } = answer;
    let executables = inputs
        .iter()
        .map(|input| {
            files
                .read(&input.path)
                .map(app::in_process::Executable::new)
        })
        .collect::<Result<Vec<_>>>()?;
    let memory = limits.memory()?;
    let mut control = limits.control(clock)?;
    app::names::refuse_absent(&executables, named, &memory, &mut control)?;
    // Image names are presentation, built before the analysis on the same
    // control: one budget for the whole operation, and a completed analysis
    // is never lost to them.
    let images = match format {
        Format::Human => executables
            .iter()
            .map(|executable| {
                app::symbols::image_symbols(executable, &memory, &mut control)
                    .map(|symbols| symbols.map(oer_tools_analysis_cli::listing::ImageSymbols::new))
            })
            .collect::<Result<Vec<_>>>()?,
        Format::Json => Vec::new(),
    };
    // The string sections the named functions' objects hold, read on the
    // same control before the analysis, like the image names.
    let strings = match format {
        Format::Human => {
            app::symbols::string_sections(&executables, &names, &memory, &mut control)?
        }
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
        &oer_tools_analysis_riscv_lift::RiscvDecoder,
        &memory,
        &mut control,
        &mut |outcome, _| {
            match outcome {
                app::library::LibraryOutcome::Analyzed(analyzed) if wanted(analyzed.function) => {
                    functions.push(oer_tools_analysis_cli::wire::NamedFunction::Analyzed {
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
                    functions.push(oer_tools_analysis_cli::wire::NamedFunction::Blocked {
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
        if let oer_tools_analysis_cli::wire::NamedFunction::Analyzed { records, .. } = function {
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
            let document = oer_tools_analysis_cli::wire::FunctionRecordsDocument {
                schema: oer_tools_analysis_cli::wire::FUNCTION_RECORDS_SCHEMA,
                analysis_resources: limits.resources(&memory, &control, limited)?,
                inputs: inputs
                    .iter()
                    .zip(&executables)
                    .map(
                        |(input, executable)| oer_tools_analysis_cli::wire::RegisterAccessInput {
                            role: input.role.clone(),
                            sha256: executable.id().clone(),
                        },
                    )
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
                    oer_tools_analysis_cli::wire::NamedFunction::Analyzed {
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
                        oer_tools_analysis_cli::listing::listing(
                            records,
                            images.get(function.input as usize).and_then(Option::as_ref),
                            &app::symbols::referenced_strings(function, records, &strings),
                        )
                        .iter()
                        .try_for_each(|line| writeln!(out, "{line}"))
                    })
                    .and_then(|()| {
                        jump_tables.iter().try_for_each(|table| {
                            writeln!(out, "{}", oer_tools_analysis_cli::jump_table::human(table))
                        })
                    }),
                    oer_tools_analysis_cli::wire::NamedFunction::Blocked { function, reason } => {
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
    old: Vec<Input>,
    new: Vec<Input>,
    ranges: Vec<oer_tools_analysis_blobray_domain::ImageRegion>,
    assumptions: app::library::Assumptions<'_>,
    limits: InProcessOptions,
    files: &mut impl Inputs,
    answer: Answer<'_, impl oer_portable_clock::Clock, impl Write>,
) -> Result<ExitCode> {
    let Answer {
        clock,
        format,
        sink,
    } = answer;
    let mut read = |inputs: Vec<Input>| -> Result<(Vec<Input>, Vec<app::in_process::Executable>)> {
        let executables = inputs
            .iter()
            .map(|input| {
                files
                    .read(&input.path)
                    .map(app::in_process::Executable::new)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok((inputs, executables))
    };
    let (old_inputs, old) = read(old)?;
    let (new_inputs, new) = read(new)?;
    let memory = limits.memory()?;
    let mut control = limits.control(clock)?;
    let (diff, limited) = app::mmio_diff::mmio_diff(
        &old,
        &new,
        assumptions,
        &ranges,
        &oer_tools_analysis_riscv_lift::RiscvDecoder,
        &memory,
        &mut control,
    )?;
    let mut out = std::io::BufWriter::new(sink);
    match format {
        Format::Json => {
            let document = oer_tools_analysis_cli::wire::MmioDiffDocument {
                schema: oer_tools_analysis_cli::wire::MMIO_DIFF_SCHEMA,
                analysis_resources: limits.resources(&memory, &control, limited)?,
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
            out.write_all(oer_tools_analysis_cli::mmio::render(&diff).as_bytes())
                .map_err(io_error)?;
        }
    }
    out.flush().map_err(io_error)?;
    Ok(ExitCode::SUCCESS)
}

/// List the symbols of `inputs`, optionally those `pattern` selects.
fn symbols(
    inputs: Vec<Input>,
    pattern: Option<String>,
    limits: InProcessOptions,
    files: &mut impl Inputs,
    answer: Answer<'_, impl oer_portable_clock::Clock, impl Write>,
) -> Result<ExitCode> {
    let Answer {
        clock,
        format,
        sink,
    } = answer;
    let executables = inputs
        .iter()
        .map(|input| {
            files
                .read(&input.path)
                .map(app::in_process::Executable::new)
        })
        .collect::<Result<Vec<_>>>()?;
    let memory = limits.memory()?;
    let mut control = limits.control(clock)?;
    let mut rows = Vec::new();
    for (index, (input, executable)) in inputs.iter().zip(&executables).enumerate() {
        let inventory = app::captured::inventory(executable, &memory, &mut control)?;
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
            let document = oer_tools_analysis_cli::wire::SymbolsDocument {
                schema: oer_tools_analysis_cli::wire::SYMBOLS_SCHEMA,
                analysis_resources: limits.resources(
                    &memory,
                    &control,
                    AnalysisLimited::default(),
                )?,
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

/// List the strings of the read-only data sections of `inputs`.
fn strings(
    inputs: Vec<Input>,
    member: Option<String>,
    minimum: std::num::NonZeroUsize,
    limits: InProcessOptions,
    files: &mut impl Inputs,
    answer: Answer<'_, impl oer_portable_clock::Clock, impl Write>,
) -> Result<ExitCode> {
    let Answer {
        clock,
        format,
        sink,
    } = answer;
    let executables = inputs
        .iter()
        .map(|input| {
            files
                .read(&input.path)
                .map(app::in_process::Executable::new)
        })
        .collect::<Result<Vec<_>>>()?;
    let memory = limits.memory()?;
    let mut control = limits.control(clock)?;
    let rows = app::symbols::string_rows(
        &executables,
        member.as_deref(),
        minimum,
        &memory,
        &mut control,
    )?;
    let mut out = std::io::BufWriter::new(sink);
    match format {
        Format::Json => {
            let document = oer_tools_analysis_cli::wire::StringsDocument {
                schema: oer_tools_analysis_cli::wire::STRINGS_SCHEMA,
                analysis_resources: limits.resources(
                    &memory,
                    &control,
                    AnalysisLimited::default(),
                )?,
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
    inputs: &[Input],
    executables: &[app::in_process::Executable],
) -> Vec<oer_tools_analysis_cli::wire::RegisterAccessInput> {
    inputs
        .iter()
        .zip(executables)
        .map(
            |(input, executable)| oer_tools_analysis_cli::wire::RegisterAccessInput {
                role: input.role.clone(),
                sha256: executable.id().clone(),
            },
        )
        .collect()
}

fn io_error(e: std::io::Error) -> Error {
    oer_tools_analysis_riscv_model::storage_io(e)
}

fn invalid(message: &str) -> Error {
    Error::new(ErrorCode::InvalidRequest, message)
}

/// One `ROLE=PATH` or `ROLE=pin:CHIP/ID` input, at the file it names.
struct Input {
    role: String,
    path: PathBuf,
}

/// What one `--input` names, before the file is looked for.
#[derive(Debug, PartialEq)]
struct Binding {
    role: String,
    location: Location,
}

/// Where a binding's file lies.
#[derive(Debug, PartialEq)]
enum Location {
    /// A path the caller gives.
    Path(PathBuf),
    /// The pinned vendor artifact `id` of `chip`.
    Pin { chip: String, id: String },
}

/// Where the inputs a command names come from: the host's files and the
/// vendor store ([`HostInputs`]), or bytes in memory in a test.
trait Inputs {
    /// The file `binding` names.
    fn resolve(&mut self, binding: Binding) -> Result<Input>;
    /// The bytes of the file at `path`.
    fn read(&mut self, path: &std::path::Path) -> Result<Vec<u8>>;
}

/// The host's files, and the vendor store whose pins are fetched under
/// `parent`; held by no test.
struct HostInputs {
    parent: oer_tools_os_process::Parent,
}

impl Inputs for HostInputs {
    /// A pin fetched and verified against its SHA-256; a path that does
    /// not lie in the vendor store, which a vendor artifact is read by its
    /// pin instead.
    fn resolve(&mut self, Binding { role, location }: Binding) -> Result<Input> {
        let path = match location {
            Location::Pin { chip, id } => {
                let root = root()?;
                chip_facts::check(&oer_tools_os_durable::Host, &root, &chip)?;
                oer_tools_pins_artifacts::artifacts::ensure(
                    self.parent,
                    &oer_tools_os_durable::Host,
                    &root,
                    &chip,
                    &id,
                )
                .map_err(|error| invalid(&format!("pin {chip}/{id}: {error}")))?
            }
            Location::Path(path) => {
                refuse_store_path(&path)?;
                path
            }
        };
        Ok(Input { role, path })
    }

    fn read(&mut self, path: &std::path::Path) -> Result<Vec<u8>> {
        std::fs::read(path).map_err(io_error)
    }
}

/// The repository this tool runs in, whose pins name the vendor artifacts.
fn root() -> Result<PathBuf> {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .map_err(io_error)
}

/// The inputs `values` name, each read by [`parse_binding`] and resolved
/// by `files` in turn.
fn parse_inputs(files: &mut impl Inputs, values: Vec<OsString>) -> Result<Vec<Input>> {
    values
        .into_iter()
        .map(|value| files.resolve(parse_binding(value)?))
        .collect()
}

/// `ROLE=PATH`, or `ROLE=pin:CHIP/ID` for the pinned vendor artifact `ID`
/// of `CHIP`.
fn parse_binding(value: OsString) -> Result<Binding> {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let bytes = value.as_os_str().as_bytes();
    let split = bytes
        .iter()
        .position(|b| *b == b'=')
        .ok_or_else(|| invalid("expected ROLE=PATH or ROLE=pin:CHIP/ID"))?;
    let role = std::str::from_utf8(&bytes[..split])
        .map_err(|_| invalid("role must be UTF-8"))?
        .to_owned();
    if split + 1 == bytes.len() {
        return Err(invalid("input path is empty"));
    }
    let value = &bytes[split + 1..];
    if let Some(pin) = value.strip_prefix(b"pin:") {
        let pin = std::str::from_utf8(pin).map_err(|_| invalid("pin must be UTF-8"))?;
        let (chip, id) = pin
            .split_once('/')
            .ok_or_else(|| invalid("expected pin:CHIP/ID"))?;
        return Ok(Binding {
            role,
            location: Location::Pin {
                chip: chip.to_owned(),
                id: id.to_owned(),
            },
        });
    }
    Ok(Binding {
        role,
        location: Location::Path(PathBuf::from(OsString::from_vec(value.to_vec()))),
    })
}

/// Refuse `path` when it lies in the vendor store: a vendor artifact is
/// read by its pin, which verifies it.
fn refuse_store_path(path: &std::path::Path) -> Result<()> {
    let store = oer_tools_pins_artifacts::artifacts::store()
        .map_err(|error| invalid(&format!("vendor store: {error}")))?;
    refuse_inside(
        &oer_tools_os_durable::Host,
        path,
        &[&store, &root()?.join("target/vendor")],
    )
}

/// Refuse `path` when it resolves in `fs` below one of `stores`.
fn refuse_inside(
    fs: &dyn oer_tools_os_durable::FileSystem,
    path: &std::path::Path,
    stores: &[&std::path::Path],
) -> Result<()> {
    let Ok(resolved) = fs.canonicalize(path) else {
        return Ok(());
    };
    if stores.iter().any(|store| {
        fs.canonicalize(store)
            .is_ok_and(|store| resolved.starts_with(store))
    }) {
        return Err(invalid(&format!(
            "{} is a vendor artifact: name it by its pin, ROLE=pin:CHIP/ID",
            path.display()
        )));
    }
    Ok(())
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
    inputs: Vec<Input>,
    query: RegisterQuery<'_>,
    assumptions: app::library::Assumptions<'_>,
    limits: InProcessOptions,
    files: &mut impl Inputs,
    answer: Answer<'_, impl oer_portable_clock::Clock, impl Write>,
) -> Result<ExitCode> {
    let Answer {
        clock,
        format,
        sink,
    } = answer;
    let executables = inputs
        .iter()
        .map(|input| {
            files
                .read(&input.path)
                .map(app::in_process::Executable::new)
        })
        .collect::<Result<Vec<_>>>()?;
    let roles: Vec<&str> = inputs.iter().map(|input| input.role.as_str()).collect();
    register_accesses_document(
        &roles,
        &executables,
        query,
        assumptions,
        &limits,
        Answer {
            clock,
            format,
            sink,
        },
    )
}

/// The `register-accesses` answer over `executables`, written to `sink` in
/// `format` once the whole analysis has succeeded: a failure after the first
/// record leaves `sink` untouched. The document is built in memory first,
/// outside the operation's `WorkingMemory`.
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
    answer: Answer<'_, impl oer_portable_clock::Clock, impl Write>,
) -> Result<ExitCode> {
    let Answer {
        clock,
        format,
        sink,
    } = answer;
    let memory = limits.memory()?;
    let mut control = limits.control(clock)?;
    app::names::refuse_absent(executables, named, &memory, &mut control)?;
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
            .map(
                |(role, executable)| oer_tools_analysis_cli::wire::RegisterAccessInput {
                    role: (*role).to_owned(),
                    sha256: executable.id().clone(),
                },
            )
            .collect();
        write!(
            out,
            "{{\"schema\":{},\"inputs\":{},\"abi\":{},\"call_summaries\":{},\"read_only\":{}",
            oer_tools_analysis_cli::wire::REGISTER_ACCESSES_SCHEMA,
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
        &oer_tools_analysis_riscv_lift::RiscvDecoder,
        &memory,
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
                    .map(oer_tools_analysis_cli::call_arguments::human)
                    .collect::<Vec<_>>()
                    .join(", ");
                writeln!(
                    out,
                    "{} +{site:#x} {}({arguments}) -> x{register}: {}",
                    String::from_utf8_lossy(function.name.as_deref().unwrap_or(b"?")),
                    callee.name.as_deref().unwrap_or("?"),
                    oer_tools_analysis_cli::mmio::reads(reads)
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
            serde_json::to_string(&limits.resources(&memory, &control, limited)?)
                .map_err(json_error)?
        )
        .map_err(io_error)?;
        writeln!(out).map_err(io_error)?;
    } else {
        if let Some(groups) = &groups {
            for line in oer_tools_analysis_cli::access_groups::human(groups) {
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
                "ROM/header {}: signature {}, a{} -> {:?}, {:?}",
                String::from_utf8_lossy(diagnostic.function.name.as_deref().unwrap_or(b"?")),
                diagnostic.signature,
                diagnostic.register.saturating_sub(10),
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
            oer_tools_analysis_cli::partial::human(&summary.partial_causes),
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
    inputs: Vec<Input>,
    named: &[app::names::Named],
    symbols: Vec<String>,
    assumptions: app::library::Assumptions<'_>,
    limits: InProcessOptions,
    files: &mut impl Inputs,
    answer: Answer<'_, impl oer_portable_clock::Clock, impl Write>,
) -> Result<ExitCode> {
    let Answer {
        clock,
        format,
        sink,
    } = answer;
    let executables = inputs
        .iter()
        .map(|input| {
            files
                .read(&input.path)
                .map(app::in_process::Executable::new)
        })
        .collect::<Result<Vec<_>>>()?;
    let memory = limits.memory()?;
    let mut control = limits.control(clock)?;
    app::names::refuse_absent(&executables, named, &memory, &mut control)?;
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
        &oer_tools_analysis_riscv_lift::RiscvDecoder,
        &memory,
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
            let document = oer_tools_analysis_cli::wire::CallArgumentsDocument {
                schema: oer_tools_analysis_cli::wire::CALL_ARGUMENTS_SCHEMA,
                analysis_resources: limits.resources(&memory, &control, limited)?,
                inputs: inputs
                    .iter()
                    .zip(&executables)
                    .map(
                        |(input, executable)| oer_tools_analysis_cli::wire::RegisterAccessInput {
                            role: input.role.clone(),
                            sha256: executable.id().clone(),
                        },
                    )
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
                                format!(
                                    "a{index}={}",
                                    oer_tools_analysis_cli::call_arguments::human(value)
                                )
                            })
                            .collect::<Vec<_>>()
                            .join(", ")
                    };
                    writeln!(
                        out,
                        "{name} (input {}) +{:x}: {} {}({arguments}){}{}",
                        caller.function.input,
                        site.offset,
                        oer_tools_analysis_cli::references::kind_human(site.kind),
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
                oer_tools_analysis_cli::partial::human(&partial_causes),
                blocked.len(),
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
    inputs: Vec<Input>,
    named: &[app::names::Named],
    symbols: Vec<String>,
    assumptions: app::library::Assumptions<'_>,
    limits: InProcessOptions,
    files: &mut impl Inputs,
    answer: Answer<'_, impl oer_portable_clock::Clock, impl Write>,
) -> Result<ExitCode> {
    let Answer {
        clock,
        format,
        sink,
    } = answer;
    let executables = inputs
        .iter()
        .map(|input| {
            files
                .read(&input.path)
                .map(app::in_process::Executable::new)
        })
        .collect::<Result<Vec<_>>>()?;
    let memory = limits.memory()?;
    let mut control = limits.control(clock)?;
    app::names::refuse_absent(&executables, named, &memory, &mut control)?;
    let mut callers = Vec::new();
    let mut blocked = Vec::new();
    let mut stored = Vec::new();
    let summary = app::library::callers(
        &executables,
        assumptions,
        &symbols,
        &oer_tools_analysis_riscv_lift::RiscvDecoder,
        &memory,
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
            let document = oer_tools_analysis_cli::wire::CallersDocument {
                schema: oer_tools_analysis_cli::wire::CALLERS_SCHEMA,
                analysis_resources: limits.resources(
                    &memory,
                    &control,
                    summary.analysis.limited.clone(),
                )?,
                inputs: inputs
                    .iter()
                    .zip(&executables)
                    .map(
                        |(input, executable)| oer_tools_analysis_cli::wire::RegisterAccessInput {
                            role: input.role.clone(),
                            sha256: executable.id().clone(),
                        },
                    )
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
                        oer_tools_analysis_cli::references::kind_human(reference.kind),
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
                oer_tools_analysis_cli::partial::human(&partial_causes),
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
mod input_tests {
    use super::*;

    #[test]
    fn a_path_into_a_vendor_store_is_refused_and_others_pass() {
        let fs = oer_tools_os_durable::Memory::new();
        let store = std::path::Path::new("/cache/vendor");
        let pinned = store.join("libphy.a");
        let own = std::path::Path::new("/work/image.elf");
        fs.put(&pinned, b"x").unwrap();
        fs.put(own, b"x").unwrap();
        fs.symlink(store, std::path::Path::new("/checkout/target/vendor"))
            .unwrap();
        let error = refuse_inside(&fs, &pinned, &[store]).unwrap_err();
        assert!(error.to_string().contains("ROLE=pin:CHIP/ID"), "{error}");
        // A path through a link into the store is the store's.
        let linked = std::path::Path::new("/checkout/target/vendor/libphy.a");
        refuse_inside(&fs, linked, &[store]).unwrap_err();
        refuse_inside(&fs, own, &[store]).unwrap();
        // A path that names nothing is the reader's to refuse.
        refuse_inside(&fs, std::path::Path::new("/work/none.elf"), &[store]).unwrap();
    }

    #[test]
    fn a_pin_names_its_chip_and_id() {
        let error = parse_binding("lib=pin:libphy".into()).unwrap_err();
        assert!(error.to_string().contains("pin:CHIP/ID"), "{error}");
        assert_eq!(
            parse_binding("lib=pin:esp32s31/libphy".into()).unwrap(),
            Binding {
                role: "lib".into(),
                location: Location::Pin {
                    chip: "esp32s31".into(),
                    id: "libphy".into()
                }
            }
        );
        assert_eq!(
            parse_binding("image=a=b.elf".into()).unwrap(),
            Binding {
                role: "image".into(),
                location: Location::Path("a=b.elf".into())
            }
        );
        for (value, refusal) in [
            ("image.elf", "expected ROLE=PATH"),
            ("image=", "input path is empty"),
        ] {
            let error = parse_binding(value.into()).unwrap_err().to_string();
            assert!(error.contains(refusal), "{value}: {error}");
        }
    }
}

#[cfg(test)]
mod cli_tests {
    use super::*;
    use clap::CommandFactory as _;

    /// Virtual time, which stands still: no deadline on it passes.
    fn clock() -> oer_portable_time_virtual::VirtualClock<1> {
        oer_portable_time_virtual::VirtualClock::new()
    }

    #[test]
    fn the_inventory_profile_is_a_profile_of_the_command_line() {
        for name in ["blobray-cli", "signature-corpus", "register-inventory"] {
            let cli = Cli::try_parse_from([
                "blobray",
                "register-accesses",
                "--analysis-profile",
                name,
                "--input",
                "library=a.elf",
            ])
            .unwrap();
            let Command::RegisterAccesses { limits, .. } = cli.command else {
                panic!("register-accesses");
            };
            assert_eq!(limits.analysis_profile.name(), name);
        }
        assert!(
            Cli::try_parse_from([
                "blobray",
                "register-accesses",
                "--analysis-profile",
                "image-checks",
                "--input",
                "library=a.elf",
            ])
            .is_err()
        );
    }

    #[test]
    fn grammar_and_successful_format_are_owned_by_clap() {
        Cli::command().debug_assert();
        let cli = Cli::try_parse_from([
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
        let cli = Cli::try_parse_from([
            "blobray",
            "symbols",
            "--input",
            "library=a.elf",
            "--working-memory-mib",
            "7",
            "--timeout-secs",
            "19",
            "--max-work-units",
            "12345",
        ])
        .expect("resource flags");
        let Command::Symbols { limits, .. } = cli.command else {
            panic!("symbols command")
        };
        let memory = limits.memory().expect("memory");
        let resources = limits
            .resources(
                &memory,
                &limits.control(clock()).expect("deadline"),
                AnalysisLimited::default(),
            )
            .expect("resource report");
        assert_eq!(resources.profile, AnalysisProfile::BlobrayCli);
        for (name, profile) in [
            ("blobray-cli", AnalysisProfile::BlobrayCli),
            ("signature-corpus", AnalysisProfile::SignatureCorpus),
        ] {
            let cli = Cli::try_parse_from([
                "blobray",
                "symbols",
                "--input",
                "library=a.elf",
                "--analysis-profile",
                name,
            ])
            .expect("profile");
            let Command::Symbols { limits, .. } = cli.command else {
                panic!("symbols command")
            };
            let memory = limits.memory().expect("memory");
            let report = limits
                .resources(
                    &memory,
                    &limits.control(clock()).expect("deadline"),
                    AnalysisLimited::default(),
                )
                .expect("report");
            assert_eq!(report.profile, profile);
            assert_eq!(report.limits.operation, profile.limits());
        }
        assert_eq!(
            resources.limits.operation,
            OperationLimits {
                work_units: 12345,
                working_memory_bytes: 7 * MIB,
                timeout_ms: 19000
            }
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
            let error = Cli::try_parse_from(&args)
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
        let error = Cli::try_parse_from(["blobray", "unknown"]).err().unwrap();
        assert!(parse_error_json(&["blobray".into(), "unknown".into()], &error).is_none());
    }

    #[test]
    fn a_field_width_is_a_load_or_store_width() {
        let parse = |width: &str| {
            Cli::try_parse_from([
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
            assert_eq!(parsed.map(u32::from), width.parse().ok());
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
            Cli::try_parse_from([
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

    #[test]
    fn the_largest_timeout_is_refused_without_a_panic() {
        let parse = |secs: String| {
            Cli::try_parse_from([
                "blobray",
                "symbols",
                "--input",
                "library=a.elf",
                "--timeout-secs",
                &secs,
            ])
        };
        let error = parse(u64::MAX.to_string()).err().expect("largest timeout");
        assert_eq!(error.exit_code(), 2);
        assert!(error.to_string().contains("milliseconds"), "{error}");
        let Command::Symbols { limits, .. } = parse((u64::MAX / 1000).to_string())
            .expect("the largest representable timeout")
            .command
        else {
            panic!("symbols");
        };
        assert_eq!(limits.timeout().ms, u64::MAX / 1000 * 1000);
        // The time contract's clock holds no deadline this far ahead: it is
        // refused, naming the flag.
        let error = limits.control(clock()).err().expect("beyond the clock");
        assert!(error.to_string().contains("--timeout-secs"), "{error}");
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
        app::in_process::Executable::new(object.write().unwrap())
    }

    /// The `register-accesses` document over [`two_loads`] with a budget of
    /// `work` units, in `format`, and what reached the sink.
    fn accesses(work: u64, format: Format) -> (Result<ExitCode>, Vec<u8>) {
        let cli = Cli::try_parse_from([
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
            assumptions.analysis(),
            &limits,
            Answer {
                clock: clock(),
                format,
                sink: &mut sink,
            },
        );
        (result, sink)
    }

    #[test]
    fn a_run_that_fails_after_its_first_record_writes_nothing() {
        let (result, document) = accesses(
            oer_tools_analysis_riscv_model::DEFAULT_WORK_UNITS,
            Format::Json,
        );
        result.expect("the whole analysis");
        let parsed: serde_json::Value = serde_json::from_slice(&document).unwrap();
        assert_eq!(parsed["records"].as_array().map(Vec::len), Some(2));
        // The smallest budget the whole run fits in, then one unit less.
        let (mut low, mut high) = (0, oer_tools_analysis_riscv_model::DEFAULT_WORK_UNITS);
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
        let memory = oer_tools_analysis_riscv_model::WorkingMemory::new(64 << 20).unwrap();
        let mut records = 0;
        let error = app::library::register_accesses(
            &[two_loads()],
            app::library::Assumptions::default(),
            &[],
            &oer_tools_analysis_riscv_lift::RiscvDecoder,
            &memory,
            &mut app::in_process::Limits::new(low, clock(), oer_portable_time_virtual::START),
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
        let memory = oer_tools_analysis_riscv_model::WorkingMemory::new(64 << 20).unwrap();
        let refuse = |args: &[&str]| {
            let mut argv = vec!["blobray"];
            argv.extend_from_slice(args);
            argv.extend_from_slice(&["--input", "library=a.elf"]);
            let named = Cli::try_parse_from(argv).unwrap().command.named();
            app::names::refuse_absent(&[two_loads()], &named, &memory, &mut || Ok(()))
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
            (ErrorCode::TimedOut, 5),
            (ErrorCode::Invariant, 70),
        ] {
            assert_eq!(exit_status(code), status, "{code:?}");
        }
    }
}
