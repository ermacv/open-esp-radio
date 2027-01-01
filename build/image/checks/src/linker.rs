//! The image linker.
//!
//! rustc runs this program in place of `rust-lld` for every image. It reads
//! its own inputs (arguments, `@file` response files, `-l` libraries found on
//! the `-L` paths, and every member of an archive) and refuses a link in
//! which an input section the runtime linker script places in a region the
//! boot zeroes (the chip profile's `[staged] zeroed-inputs`, handed over in
//! `OER_IMAGE_ZEROED_INPUTS`) carries an
//! initializer: bytes other than zero, or a relocation. Those regions are
//! `NOLOAD`, so such an initializer would be dropped without a trace in the
//! image. LLVM emits a named section such as `.psram.bss.x` as `PROGBITS`
//! even for zero bytes, so the type alone does not decide. It also refuses
//! an ELF object whose declared architecture (`Tag_RISCV_arch`) is no subset
//! of the image's harts' (`OER_IMAGE_HARTS_ISA`, the chip facts' `isa`):
//! one that declares none, a name of another base, a name the ISA reader
//! does not know, or a name the harts do not hold. Otherwise it runs
//! `rust-lld -flavor gnu` with the same arguments, as rustc would for the
//! target's `rust-lld` linker.
//!
//! Links using the staged runtime script require an analysis specification
//! and reuse the interrupt analysis to place strict cached code with one
//! additional link, to size the IRQ stacks, and the per-hart task stacks of an
//! image that declares it proven, from their bounds. Other links ignore the
//! specification.

use oer_build_chip_render::parts;
use std::{
    ffi::{OsStr, OsString},
    fmt,
    path::{Path, PathBuf},
};

pub mod hot;
pub mod isr_stacks;
pub mod stack;
pub mod strict;
use oer_analysis_elf::{File, Reason};
use oer_analysis_riscv_program::attributes::{self, Architecture};
use oer_analysis_riscv_program::mapping::is_mapping_symbol;
use oer_os_files::{FileSystem, Kind};
use oer_os_process::{Parent, Program, owned::Child};
use oer_portable_machine_isa::{BaseIsa, Isa, Name, Xlen};
use oer_portable_values_address_space::Offset;
use oer_portable_values_bounded::Set;
use strict::InputSection;

/// An input section bound for a zeroed region that carries an initializer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InitializedZeroSection {
    /// The input file, and the archive member when it is one.
    pub file: String,
    pub section: String,
    /// Its bytes other than zero.
    pub nonzero_bytes: u64,
    /// Its relocations: addresses the initializer would hold.
    pub relocations: u64,
    /// The symbols defined in the section.
    pub symbols: Vec<String>,
}

impl fmt::Display for InitializedZeroSection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: section {} is zeroed at boot but carries an initializer \
             ({} bytes other than zero, {} relocations)",
            self.file, self.section, self.nonzero_bytes, self.relocations
        )?;
        if !self.symbols.is_empty() {
            write!(f, " (symbols: {})", self.symbols.join(", "))?;
        }
        Ok(())
    }
}

/// A file of linker arguments, one per line, that the image pipeline hands
/// the link of an image on `oer`: its chip's runtime layout,
/// which such an image's own build script does not set.
pub const RUNTIME_LINK_ENV: &str = "OER_IMAGE_RUNTIME_LINK";

/// The ISA string of the image's harts (the chip facts' `isa`) that the
/// image pipeline hands a link: every ELF object among its inputs is held
/// against it.
pub const HARTS_ISA_ENV: &str = "OER_IMAGE_HARTS_ISA";

/// The variable naming the file a link appends the time of each of its
/// steps to, one JSON line a step
/// ([`oer_build_image_report::steps::Step`]); the image pipeline names
/// one a stage and reads it into the image's record.
pub const STEPS_ENV: &str = "OER_IMAGE_LINK_STEPS";

/// What the image pipeline hands a link in its environment, which the
/// linker's `main` reads.
#[derive(Clone, Debug, Default)]
pub struct Handed {
    /// The file [`RUNTIME_LINK_ENV`] names.
    pub runtime_link: Option<PathBuf>,
    /// The analysis specification [`strict::SPEC_ENV`] names.
    pub spec: Option<PathBuf>,
    /// The string [`HARTS_ISA_ENV`] holds.
    pub harts_isa: Option<String>,
    /// The file [`STEPS_ENV`] names.
    pub steps: Option<PathBuf>,
    /// The image's stack sizes, each by its environment variable
    /// (`oer_build_chip_facts::stacks::size_environment`).
    pub stack_sizes: Vec<(String, String)>,
}

/// What the image's harts hold, read once from their ISA string: the set
/// every link input's declared architecture is held against. Sets are
/// compared, not strings: a compiler writes the names a set implies
/// (`zmmul` of `m`), and a name wholly made of the harts' parts (`b`,
/// `zce`), as it likes ([`Isa::composed`]).
#[derive(Clone, Copy, Debug)]
pub struct Harts<'a> {
    isa: &'a str,
    xlen: Xlen,
    base: BaseIsa,
    held: Set<Name>,
}

impl<'a> Harts<'a> {
    /// The harts of the ISA string `isa`, refused when it is none or
    /// writes a name the ISA reader does not know.
    ///
    /// # Errors
    ///
    /// `isa` is no ISA string, or writes an unknown name.
    pub fn read(isa: &'a str) -> std::result::Result<Self, String> {
        let parsed =
            Isa::parse(isa).map_err(|error| format!("the harts' ISA `{isa}`: {error:?}"))?;
        if let Some(unknown) = parsed.unknown().next() {
            return Err(format!(
                "the harts' ISA `{isa}` writes `{unknown}`, which the ISA reader does not know"
            ));
        }
        Ok(Self {
            isa,
            xlen: parsed.xlen(),
            base: parsed.base(),
            held: parsed.composed(),
        })
    }
}

/// Whether the object `file` can put nothing into the image: it has no
/// allocated section (no byte) and no defined symbol (no address, an
/// absolute one included).
fn puts_nothing(file: &oer_analysis_elf::Contents<'_>) -> bool {
    !file.sections().any(|section| section.allocated)
        && !file.symbols().any(|symbol| symbol.defined())
}

/// Refuses the ELF object `name` unless the architecture it declares is
/// one the harts run: its width and base theirs, every name it writes
/// known to the ISA reader, and every name it holds one they hold. An
/// object that declares none is refused: every object an image's link
/// takes from its compiler declares one.
fn check_architecture(
    name: &str,
    file: &oer_analysis_elf::Contents<'_>,
    harts: Harts<'_>,
) -> std::result::Result<(), String> {
    let declared = match attributes::architecture(file)
        .map_err(|error| format!("{name}: its build attributes cannot be read: {error}"))?
    {
        Architecture::Declared(declared) => declared,
        Architecture::Undeclared => {
            return Err(format!(
                "{name}: declares no architecture (`Tag_RISCV_arch`), which the harts' `{}` \
                 is held against",
                harts.isa
            ));
        }
    };
    let isa = Isa::parse(declared)
        .map_err(|error| format!("{name}: declares `{declared}`, no ISA string: {error:?}"))?;
    if (isa.xlen(), isa.base()) != (harts.xlen, harts.base) {
        return Err(format!(
            "{name}: declares `{declared}`, of another width or base than the harts' `{}`",
            harts.isa
        ));
    }
    if let Some(unknown) = isa.unknown().next() {
        return Err(format!(
            "{name}: declares `{declared}`, whose `{unknown}` the ISA reader does not know"
        ));
    }
    let outside = isa.composed().without(harts.held);
    if !outside.is_empty() {
        let names: Vec<&str> = outside.members().map(Name::text).collect();
        return Err(format!(
            "{name}: declares `{declared}`, which holds {} outside the harts' `{}`",
            names.join(", "),
            harts.isa
        ));
    }
    Ok(())
}

/// The arguments of the [`Handed::runtime_link`] file at `path` in `fs`,
/// after the link's own.
fn runtime_link(
    fs: &dyn FileSystem,
    path: Option<&Path>,
    arguments: &mut Vec<OsString>,
) -> std::result::Result<(), String> {
    let Some(path) = path else {
        return Ok(());
    };
    let text = fs
        .read(path)
        .and_then(|bytes| String::from_utf8(bytes).map_err(std::io::Error::other))
        .map_err(|error| format!("{}: {error}", path.display()))?;
    arguments.extend(
        text.lines()
            .filter(|line| !line.is_empty())
            .map(OsString::from),
    );
    Ok(())
}

/// Lower the linker's heap limit (`oer_os_process::heap`), first in
/// its `main`; a refusal is printed, with the exit code to end with.
///
/// # Errors
///
/// The operating system refused to read or set the limit.
pub fn limit_heap() -> Result<(), std::process::ExitCode> {
    oer_os_process::heap::limit(oer_os_process::heap::TOOL_DATA_BYTES).map_err(|error| {
        eprintln!("oer-image-linker: the heap's limit: {error}");
        std::process::ExitCode::FAILURE
    })
}

/// Run the link: check its inputs, then the real linker. Returns the exit
/// code. `rust-lld`, and the downloads of a ROM ELF the store lacks, start
/// under `parent`; the files are in `fs`, and `handed` is what the pipeline handed the link.
/// Each step's time is measured by `clock` and appended to the file
/// [`Handed::steps`] names, where it names one, once the link succeeded.
pub fn run(
    parent: Parent,
    fs: &dyn FileSystem,
    clock: oer_build_image_report::steps::Clock<'_>,
    arguments: Vec<OsString>,
    zeroed: &[String],
    handed: &Handed,
) -> i32 {
    let mut laps = oer_build_image_report::steps::Laps::start(clock);
    let mut arguments = match expand_response_files(fs, arguments) {
        Ok(arguments) => arguments,
        Err(error) => {
            eprintln!("oer-image-linker: {error}");
            return 1;
        }
    };
    if let Err(error) = runtime_link(fs, handed.runtime_link.as_deref(), &mut arguments) {
        eprintln!("oer-image-linker: {error}");
        return 1;
    }
    let harts = match handed.harts_isa.as_deref().map(Harts::read) {
        Some(Ok(harts)) => harts,
        Some(Err(error)) => {
            eprintln!("oer-image-linker: {error}");
            return 1;
        }
        None => {
            eprintln!(
                "oer-image-linker: the image pipeline handed no harts' ISA ({HARTS_ISA_ENV}); \
                 build images through cargo fw build, cargo fw probe or cargo hil"
            );
            return 1;
        }
    };
    let Inspection {
        violations,
        sections,
        data,
        notes,
    } = match inspect_inputs(fs, &arguments, zeroed, harts) {
        Ok(inspection) => inspection,
        Err(error) => {
            eprintln!("oer-image-linker: {error}");
            return 1;
        }
    };
    for note in &notes {
        eprintln!("oer-image-linker: {note}");
    }
    laps.lap("the inputs' inspection");
    if !violations.is_empty() {
        for violation in &violations {
            eprintln!("oer-image-linker: {violation}");
        }
        eprintln!(
            "oer-image-linker: a static in a zeroed region must start as all zero bytes \
             (`oer_soc_espressif_family_contracts_layout::zeroed_static!`)"
        );
        return 1;
    }
    let code = match link(
        parent,
        fs,
        &mut laps,
        &mut arguments,
        strict::InputSections {
            code: &sections,
            data: &data,
        },
        Analysis {
            spec: handed.spec.as_deref(),
            stack_sizes: &handed.stack_sizes,
        },
        |arguments| run_linker(parent, arguments),
    ) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("oer-image-linker: {error}");
            1
        }
    };
    if code != 0 {
        return code;
    }
    match handed
        .steps
        .as_deref()
        .map(|file| write_steps(fs, file, laps.steps()))
    {
        Some(Err(error)) => {
            eprintln!("oer-image-linker: the steps' times: {error}");
            1
        }
        Some(Ok(())) | None => code,
    }
}

/// Append `steps` to `file` in `fs`, one JSON line a step.
fn write_steps(
    fs: &dyn FileSystem,
    file: &Path,
    steps: Vec<oer_build_image_report::steps::Step>,
) -> crate::Result<()> {
    let mut text = String::new();
    for step in steps {
        text.push_str(&serde_json::to_string(&step)?);
        text.push('\n');
    }
    // The pipeline makes the file, empty, before its build.
    fs.open_append(file, oer_os_files::Creation::Existing)?
        .write_all(text.as_bytes())?;
    Ok(())
}

/// What a runtime link analyses its image from: the analysis
/// specification and the image's stack sizes, as [`Handed`] holds them.
#[derive(Clone, Copy)]
struct Analysis<'a> {
    spec: Option<&'a Path>,
    stack_sizes: &'a [(String, String)],
}

fn link(
    parent: Parent,
    fs: &dyn FileSystem,
    laps: &mut oer_build_image_report::steps::Laps<'_>,
    arguments: &mut Vec<OsString>,
    sections: strict::InputSections<'_>,
    image: Analysis<'_>,
    mut run_linker: impl FnMut(&[OsString]) -> i32,
) -> crate::Result<i32> {
    let Analysis { spec, stack_sizes } = image;
    crate::codegen::linker_arguments(arguments)?;
    if !uses_runtime_script(arguments) {
        let code = run_linker(arguments);
        laps.lap("the link");
        return Ok(code);
    }
    let spec_path = spec.ok_or_else(|| {
        let output = output_file(arguments);
        let binary = output
            .as_deref()
            .and_then(std::path::Path::file_name)
            .unwrap_or_else(|| OsStr::new("<unknown bin>"))
            .to_string_lossy();
        format!(
            "{binary}: runtime link requires {name}; build runtime images through \
             cargo fw build, cargo fw probe or cargo hil",
            name = strict::SPEC_ENV,
        )
    })?;
    let mut inputs = oer_os_files::inputs::Inputs::tracked();
    let spec = strict::Spec::read(fs, spec_path, &mut inputs)?;
    let profile =
        oer_build_chip_profile::Profile::load_with_inputs(fs, &spec.root, &spec.chip, &mut inputs)?;
    let rows = oer_build_chip_facts::sections::family()?;
    let (layout, _) = oer_build_chip_render::StagedLayout::tracked(&spec.chip)?;
    let harts = oer_build_chip_facts::Vectors::of(&profile.facts)?.harts;
    // The analysis-only first link reserves the image's allocations, or the
    // policy's placeholders, without guards; the final link takes the
    // sizes and guards the stack policy and the image chose.
    let variable = |name: &str| {
        stack_sizes
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
    };
    let mut stacks = oer_build_chip_render::link::first_link_stacks(&layout, harts, &variable)
        .map_err(|error| error.to_string())?;
    let directory = spec_path
        .parent()
        .ok_or("image linker specification has no directory")?;
    let output = output_file(arguments).ok_or("runtime link has no -o output ELF")?;
    // MEASURE (764/14): a layout from 10 on has the lists of its ten, of this image: the order of the path's functions, and those
    // of them that lie in the SRAM.
    let mut image_part = parts::image(&rows, spec.hot.map_or(0, u8::from))?;
    let seed = arguments.iter().find_map(|argument| {
        let argument = argument.to_str()?;
        let seed = argument.strip_prefix("--shuffle-sections=.text.*=")?;
        seed.parse::<u32>().ok()
    });
    if let Some(ten) = seed.map(|seed| seed / 10).filter(|ten| *ten != 0) {
        let fw = spec.root.join("target/fw");
        let image = directory
            .strip_prefix(&fw)
            .ok()
            .and_then(|image| image.iter().next());
        let image = image
            .ok_or("the image lies below target/fw")?
            .to_string_lossy();
        let list = |what: &str| spec.root.join(format!("target/place/{image}-{ten}.{what}"));
        let mut names = 0;
        if let Ok(sram) = std::fs::read_to_string(list("sram")) {
            image_part = parts::image(&rows, 1)?;
            let all = "*(.hot.1.text.*);";
            if !image_part.contains(all) {
                return Err("the hot level has no such line".into());
            }
            let each: Vec<_> = sram
                .lines()
                .map(|name| format!("*(.text.{name});"))
                .collect();
            names += each.len();
            image_part = image_part.replace(all, &each.join("\n    "));
        }
        let order = list("order");
        if order.exists() {
            arguments.push(format!("--symbol-ordering-file={}", order.display()).into());
            arguments.push("--no-warn-symbol-ordering".into());
            names += 1;
        }
        if names == 0 {
            return Err(format!("no list for {image}, {ten}").into());
        }
    }
    // The image's part is its choice, the same in both links; the link's
    // part of a previous build never affects the first link.
    crate::write_over(fs, directory.join(parts::IMAGE), image_part.as_bytes())?;
    let mut data = parts::LinkData {
        purpose: parts::Purpose::Analysis,
        stacks: stacks.clone(),
        strict: parts::Strict::default(),
    };
    crate::write_over(
        fs,
        directory.join(parts::LINK),
        parts::link(&rows, &data)?.as_bytes(),
    )?;
    arguments.push("-L".into());
    arguments.push(directory.into());
    laps.lap("the specification");
    let code = run_linker(arguments);
    laps.lap("the first link");
    if code != 0 {
        return failed(code, spec.sections);
    }
    let mut placement =
        strict::analyze(parent, fs, &spec, directory, &output, sections, &mut inputs)?;
    laps.lap("the analysis after the first link");
    let analysis = |fact: String| parts::Datum {
        value: 0,
        source: parts::Source::new(fact, strict::PLACEMENT),
    };
    for allocation in &placement.isr_stacks {
        let hart = stacks
            .iter_mut()
            .find(|hart| hart.hart == allocation.hart)
            .ok_or_else(|| format!("the analysis sized hart {}", allocation.hart))?;
        hart.interrupt = parts::Datum {
            value: allocation.bytes,
            ..analysis(format!("hart {}'s interrupt stack", allocation.hart))
        };
        hart.interrupt_guard = parts::Datum {
            value: allocation.guard_bytes,
            ..analysis(format!("hart {}'s interrupt stack guard", allocation.hart))
        };
        hart.interrupt_from_bound = Some(parts::Datum {
            value: u32::from(allocation.from_bound),
            ..analysis(format!(
                "whether hart {}'s interrupt stack is sized from its bound",
                allocation.hart
            ))
        });
    }
    for stack in &placement.stacks {
        let hart = stacks
            .iter_mut()
            .find(|hart| hart.hart == stack.hart)
            .ok_or_else(|| format!("the analysis sized hart {}", stack.hart))?;
        hart.task = parts::Datum {
            value: stack.bytes,
            ..analysis(format!("hart {}'s task stack", stack.hart))
        };
        hart.task_guard = parts::Datum {
            value: stack.guard_bytes,
            ..analysis(format!("hart {}'s task stack guard", stack.hart))
        };
    }
    data = parts::LinkData {
        purpose: parts::Purpose::Image,
        stacks,
        strict: placement.strict(),
    };
    crate::write_over(
        fs,
        directory.join(parts::LINK),
        parts::link(&rows, &data)?.as_bytes(),
    )?;
    let code = run_linker(arguments);
    laps.lap("the second link");
    if code != 0 {
        return failed(code, spec.sections);
    }
    strict::verify(
        parent,
        fs,
        &spec,
        &output,
        &mut placement,
        sections.data,
        &mut inputs,
    )?;
    laps.lap("the analysis after the last link");
    strict::save(fs, placement, directory, &output, inputs)?;
    laps.lap("the placement's record");
    Ok(0)
}

/// The link's own failure `code`, which has said its cause. Where the image itself puts sections
/// into the SRAM, they are named beside it: the region's overflow names the last one alone.
fn failed(
    code: i32,
    sections: oer_build_chip_profile::image_sections::ImageSections,
) -> crate::Result<i32> {
    use oer_build_chip_facts::{RuntimeRegion, StandardSection};
    let moved: Vec<String> = StandardSection::ALL
        .into_iter()
        .filter(|section| sections.of(*section) == Some(RuntimeRegion::Sram))
        .map(|section| format!("`.{}`", section.name()))
        .collect();
    if moved.is_empty() {
        return Ok(code);
    }
    Err(format!(
        "the link failed; the image puts {} into the SRAM \
         (`[package.metadata.open-radio.sections]`)",
        moved.join(", ")
    )
    .into())
}

fn uses_runtime_script(arguments: &[OsString]) -> bool {
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        let Some(text) = argument.to_str() else {
            continue;
        };
        let script = if text == "-T" || text == "--script" {
            arguments.next().and_then(|argument| argument.to_str())
        } else {
            text.strip_prefix("-T")
                .or_else(|| text.strip_prefix("--script="))
        };
        let name = script.and_then(|path| std::path::Path::new(path).file_name());
        if name == Some(OsStr::new(oer_build_chip_render::link::RUNTIME_SCRIPT)) {
            return true;
        }
    }
    false
}

fn output_file(arguments: &[OsString]) -> Option<PathBuf> {
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        let text = argument.to_str()?;
        if text == "-o" || text == "--output" {
            return arguments.next().map(PathBuf::from);
        }
        if let Some(path) = text
            .strip_prefix("--output=")
            .or_else(|| text.strip_prefix("-o").filter(|path| !path.is_empty()))
        {
            return Some(path.into());
        }
    }
    None
}

/// `rust-lld -flavor gnu` with the arguments, from the `PATH` rustc gives
/// its linker (the sysroot's tool directory), started under `parent`.
fn run_linker(parent: Parent, arguments: &[OsString]) -> i32 {
    let mut command = Program::new("rust-lld");
    if arguments.first().map(OsString::as_os_str) != Some(OsStr::new("-flavor")) {
        command.args(["-flavor", "gnu"]);
    }
    command.args(arguments);
    match Child::spawn(parent, &mut command).and_then(|mut child| child.wait()) {
        Ok(status) => status.code().unwrap_or(1),
        Err(error) => {
            eprintln!("oer-image-linker: cannot run rust-lld: {error}");
            1
        }
    }
}

/// The arguments with every `@file` in `fs` replaced by its GNU-tokenized
/// contents, recursively.
pub fn expand_response_files(
    fs: &dyn FileSystem,
    arguments: Vec<OsString>,
) -> Result<Vec<OsString>, String> {
    let mut expanded = Vec::new();
    expand_into(fs, arguments, &mut expanded, 0)?;
    Ok(expanded)
}

fn expand_into(
    fs: &dyn FileSystem,
    arguments: Vec<OsString>,
    expanded: &mut Vec<OsString>,
    depth: u32,
) -> Result<(), String> {
    if depth > 16 {
        return Err("response files nest deeper than 16".into());
    }
    for argument in arguments {
        match argument
            .to_str()
            .and_then(|argument| argument.strip_prefix('@'))
        {
            Some(path) => {
                let text = fs
                    .read(Path::new(path))
                    .and_then(|bytes| String::from_utf8(bytes).map_err(std::io::Error::other))
                    .map_err(|error| format!("cannot read response file {path}: {error}"))?;
                expand_into(
                    fs,
                    tokenize_gnu(&text)
                        .into_iter()
                        .map(OsString::from)
                        .collect(),
                    expanded,
                    depth + 1,
                )?;
            }
            None => expanded.push(argument),
        }
    }
    Ok(())
}

/// Split a GNU response file: whitespace separates arguments, a backslash
/// escapes the next character, and single or double quotes group.
pub fn tokenize_gnu(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut token = String::new();
    let mut started = false;
    let mut quote = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (_, '\\') => {
                if let Some(next) = chars.next() {
                    token.push(next);
                }
                started = true;
            }
            (Some(open), c) if c == open => quote = None,
            (Some(_), c) => token.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                started = true;
            }
            (None, c) if c.is_whitespace() => {
                if started {
                    tokens.push(core::mem::take(&mut token));
                    started = false;
                }
            }
            (None, c) => {
                token.push(c);
                started = true;
            }
        }
    }
    if started {
        tokens.push(token);
    }
    tokens
}

/// Every input of the link in `fs`: files named as arguments and `-l`
/// libraries on the `-L` paths, in argument order.
pub fn inputs(fs: &dyn FileSystem, arguments: &[OsString]) -> Vec<PathBuf> {
    let is_file = |path: &Path| matches!(fs.kind(path), Ok(Some(Kind::File)));
    let mut search = Vec::new();
    let mut libraries = Vec::new();
    let mut files = Vec::new();
    let mut iter = arguments.iter().peekable();
    while let Some(argument) = iter.next() {
        let Some(text) = argument.to_str() else {
            files.push(PathBuf::from(argument));
            continue;
        };
        if text == "-L" || text == "--library-path" {
            if let Some(path) = iter.next() {
                search.push(PathBuf::from(path));
            }
        } else if let Some(path) = text
            .strip_prefix("--library-path=")
            .or(text.strip_prefix("-L"))
        {
            search.push(PathBuf::from(path));
        } else if text == "-l" || text == "--library" {
            if let Some(name) = iter.next().and_then(|name| name.to_str()) {
                libraries.push(name.to_owned());
            }
        } else if let Some(name) = text.strip_prefix("--library=").or(text.strip_prefix("-l")) {
            libraries.push(name.to_owned());
        } else if !text.starts_with('-') {
            files.push(PathBuf::from(text));
        }
    }
    for library in libraries {
        let names = match library.strip_prefix(':') {
            Some(exact) => vec![exact.to_owned()],
            None => vec![format!("lib{library}.a")],
        };
        if let Some(found) = search
            .iter()
            .flat_map(|directory| names.iter().map(move |name| directory.join(name)))
            .find(|path| is_file(path))
        {
            files.push(found);
        }
    }
    files.retain(|path| is_file(path));
    files
}

/// The zeroed input patterns the image pipeline handed over.
pub fn zeroed_inputs() -> Vec<String> {
    std::env::var("OER_IMAGE_ZEROED_INPUTS")
        .unwrap_or_default()
        .split(',')
        .filter(|pattern| !pattern.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Whether an input section named `name` matches one of the `zeroed`
/// patterns: `name` exactly, or `name.*` for any dotted suffix.
pub fn is_zeroed_input(zeroed: &[String], name: &str) -> bool {
    zeroed
        .iter()
        .any(|pattern| match pattern.strip_suffix(".*") {
            Some(prefix) => name
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.len() > 1 && rest.starts_with('.')),
            None => name == pattern,
        })
}

/// The initialized zero sections of every ELF object among the inputs and
/// their archive members. An input that cannot be read, a malformed object,
/// a thin archive, LLVM bitcode and an object whose architecture `harts`
/// do not run are refused by name; see [`inspect_inputs`].
pub fn check_inputs(
    fs: &dyn FileSystem,
    arguments: &[OsString],
    zeroed: &[String],
    harts: Harts<'_>,
) -> Result<Vec<InitializedZeroSection>, String> {
    inspect_inputs(fs, arguments, zeroed, harts).map(|inspection| inspection.violations)
}

/// What the link check read from the link's inputs.
#[derive(Default)]
pub(crate) struct Inspection {
    violations: Vec<InitializedZeroSection>,
    /// The executable input sections.
    pub(crate) sections: Vec<InputSection>,
    /// The allocated data input sections: read-only, initialized and
    /// zero-filled.
    pub(crate) data: Vec<InputSection>,
    /// Each input that is no ELF object, named with what lld does with it.
    notes: Vec<String>,
}

/// Every input of the link, checked: an ELF object's sections are read, an
/// input that is no ELF is noted (lld reads it as a linker script), and an
/// input the check cannot read is refused by name with its reason.
pub(crate) fn inspect_inputs(
    fs: &dyn FileSystem,
    arguments: &[OsString],
    zeroed: &[String],
    harts: Harts<'_>,
) -> Result<Inspection, String> {
    let mut inspection = Inspection::default();
    for input in inputs(fs, arguments) {
        let data = fs
            .read(&input)
            .map_err(|error| format!("cannot read {}: {error}", input.display()))?;
        check_file(
            &input.display().to_string(),
            &data,
            zeroed,
            harts,
            &mut inspection,
        )?;
    }
    Ok(inspection)
}

/// Checks one input `name`: each ELF object in it, or the input itself.
/// Bitcode is refused: lld would compile it itself, after this check, so its
/// sections would go unchecked.
fn check_file(
    name: &str,
    data: &[u8],
    zeroed: &[String],
    harts: Harts<'_>,
    inspection: &mut Inspection,
) -> Result<(), String> {
    // What is neither an archive nor an ELF file is a script to lld, or
    // bitcode it would compile after this check.
    if !oer_analysis_elf::is_binary(data) && !data.starts_with(b"!<thin>\n") {
        if oer_analysis_elf::is_bitcode(data) {
            return Err(format!(
                "{name}: LLVM bitcode; the zero-init check cannot read it"
            ));
        }
        inspection
            .notes
            .push(format!("{name}: not ELF, lld reads it as a linker script"));
        return Ok(());
    }
    let file = File::read(data).map_err(|error| {
        if data.starts_with(b"\x7fELF") {
            format!("{name}: malformed ELF: {error}; the zero-init check cannot read it")
        } else {
            format!("cannot read the archive {name}: {error}")
        }
    })?;
    let archive = match file {
        File::Object(object) => {
            return check_relocatable(name, name, object.contents(), zeroed, harts, inspection);
        }
        File::Executable(_) => {
            return Err(format!(
                "{name}: a linked executable, which an image's link takes as no input"
            ));
        }
        File::Archive(archive) => archive,
    };
    for member in archive.members() {
        match member {
            // The compiler's metadata, which it takes out of each rlib that it hands to a link but of one that is
            // left out of LTO: `compiler_builtins` comes whole, with these two, at every link. They hold nothing for
            // the image, and there is nothing to tell of them. A member of these names that holds something is checked
            // as any other.
            // SOURCE: rust-lang/rust 1.101 `compiler/rustc_codegen_ssa/src/back/link.rs`, `add_static_crate`.
            Ok(member)
                if METADATA_MEMBERS.contains(&member.name.as_str())
                    && puts_nothing(member.object.contents()) => {}
            Ok(member) => check_relocatable(
                &format!("{name}({})", member.name),
                &format!("{name}:{}", member.name),
                member.object.contents(),
                zeroed,
                harts,
                inspection,
            )?,
            Err(not) => {
                let shown = format!("{name}({})", not.member);
                match not.reason {
                    Reason::NotElf(_) => inspection.notes.push(format!(
                        "{shown}: not ELF, no object lld takes from the archive"
                    )),
                    Reason::Bitcode(_)
                    | Reason::Thin
                    | Reason::Malformed(..)
                    | Reason::Unreadable(_)
                    | Reason::NotRelocatable(..) => {
                        return Err(format!(
                            "{shown}: {}; the zero-init check cannot read it",
                            not.reason
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

/// The members of an rlib that hold the compiler's metadata.
const METADATA_MEMBERS: [&str; 2] = ["lib.rmeta", "lib.rmeta-link"];

/// Checks one relocatable object, `shown` in a refusal and `selector` in
/// the strict placement's input sections.
fn check_relocatable(
    shown: &str,
    selector: &str,
    contents: &oer_analysis_elf::Contents<'_>,
    zeroed: &[String],
    harts: Harts<'_>,
    inspection: &mut Inspection,
) -> Result<(), String> {
    // An object with no allocated section and no defined symbol puts no
    // byte and no address into the image (`rustc`'s metadata members are
    // such): its architecture is not held, and the notes say so.
    if puts_nothing(contents) {
        inspection.notes.push(format!(
            "{shown}: no allocated section and no defined symbol, it puts nothing \
             into the image; its architecture is not held against the harts'"
        ));
    } else {
        check_architecture(shown, contents, harts)?;
    }
    check_object(shown, selector, contents, zeroed, inspection)
}

/// `SHF_MERGE`: the link may keep each piece of the section once.
const SHF_MERGE: u64 = 0x10;

fn check_object(
    name: &str,
    selector: &str,
    file: &oer_analysis_elf::Contents<'_>,
    zeroed: &[String],
    inspection: &mut Inspection,
) -> Result<(), String> {
    // The object's symbols, read once and held by the section each lies
    // in, in the symbol table's order.
    let mut by_section: std::collections::BTreeMap<
        oer_analysis_elf::SectionIndex,
        Vec<strict::InputSymbol>,
    > = std::collections::BTreeMap::new();
    for symbol in file
        .symbols()
        .filter(|symbol| !symbol.name.is_empty())
        .filter(|symbol| !is_mapping_symbol(symbol.name.as_bytes()))
    {
        if let oer_analysis_elf::Place::InSection { section, offset } = symbol.place {
            by_section
                .entry(section)
                .or_default()
                .push(strict::InputSymbol {
                    name: symbol.name.to_owned(),
                    offset: Offset::of_field("symbol offset", offset)
                        .map_err(|wider| wider.to_string())?,
                    size: Offset::of_field("symbol size", symbol.size)
                        .map_err(|wider| wider.to_string())?,
                });
        }
    }
    for section in file.sections() {
        if section.allocated && section.size > 0 {
            let input = InputSection {
                file: selector.to_owned(),
                index: section.index,
                name: section.name.to_owned(),
                size: Offset::of_field("section size", section.size)
                    .map_err(|wider| wider.to_string())?,
                fill: if section.nobits {
                    strict::Fill::Zero
                } else if section.writable {
                    strict::Fill::Initialized
                } else {
                    strict::Fill::ReadOnly
                },
                pieces: if section.flags & SHF_MERGE == 0 {
                    strict::Pieces::Whole
                } else {
                    strict::Pieces::Merged
                },
                symbols: by_section.remove(&section.index).unwrap_or_default(),
            };
            if section.executable {
                inspection.sections.push(input);
            } else {
                inspection.data.push(input);
            }
        }
        if !is_zeroed_input(zeroed, section.name) || section.nobits {
            continue;
        }
        let nonzero_bytes = section.data.iter().filter(|&&byte| byte != 0).count() as u64;
        let relocations = file
            .relocations(section.index)
            .map_err(|error| {
                format!(
                    "{name}: the relocations of {} cannot be read: {error}",
                    section.name
                )
            })?
            .len() as u64;
        if nonzero_bytes == 0 && relocations == 0 {
            continue;
        }
        let symbols = file
            .symbols()
            .filter(|symbol| symbol.section() == Some(section.index))
            .map(|symbol| symbol.name.to_owned())
            .filter(|symbol| !symbol.is_empty() && !is_mapping_symbol(symbol.as_bytes()))
            .collect();
        inspection.violations.push(InitializedZeroSection {
            file: name.to_owned(),
            section: section.name.to_owned(),
            nonzero_bytes,
            relocations,
            symbols,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests;
