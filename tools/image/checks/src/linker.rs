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
//! even for zero bytes, so the type alone does not decide. Otherwise it runs
//! `rust-lld -flavor gnu` with the same arguments, as rustc would for the
//! target's `rust-lld` linker.
//!
//! Links using the staged runtime script require an analysis specification
//! and reuse the interrupt analysis to place strict cached code with one
//! additional link, to size the IRQ stacks, and the per-hart task stacks of an
//! image that declares it proven, from their bounds. Other links ignore the
//! specification.

use std::{
    ffi::{OsStr, OsString},
    fmt,
    path::{Path, PathBuf},
    rc::Rc,
};

pub mod hot;
pub mod irq_stacks;
pub mod strict;
pub mod task_stack;
use oer_portable_clock::Clock;
use oer_tools_analysis_elf::Reason;
use oer_tools_os_durable::{FileSystem, Kind};
use oer_tools_os_process::{Parent, Program, owned::Child};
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
/// the link of an image on the application entry: its chip's runtime layout,
/// which such an image's own build script does not set.
pub const RUNTIME_LINK_ENV: &str = "OER_IMAGE_RUNTIME_LINK";

/// What the image pipeline hands a link in its environment, which the
/// linker's `main` reads.
#[derive(Clone, Debug, Default)]
pub struct Handed {
    /// The file [`RUNTIME_LINK_ENV`] names.
    pub runtime_link: Option<PathBuf>,
    /// The analysis specification [`strict::SPEC_ENV`] names.
    pub spec: Option<PathBuf>,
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

/// Run the link: check its inputs, then the real linker. Returns the exit
/// code. `rust-lld`, and the downloads of a ROM ELF the store lacks, start
/// under `parent`; the files are in `fs`, the analysis is timed on `clock`,
/// and `handed` is what the pipeline handed the link.
pub fn run(
    parent: Parent,
    clock: &Rc<dyn Clock>,
    fs: &dyn FileSystem,
    arguments: Vec<OsString>,
    zeroed: &[String],
    handed: &Handed,
) -> i32 {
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
    let Inspection {
        violations,
        sections,
        notes,
    } = match inspect_inputs(fs, &arguments, zeroed) {
        Ok(inspection) => inspection,
        Err(error) => {
            eprintln!("oer-image-linker: {error}");
            return 1;
        }
    };
    for note in &notes {
        eprintln!("oer-image-linker: {note}");
    }
    if !violations.is_empty() {
        for violation in &violations {
            eprintln!("oer-image-linker: {violation}");
        }
        eprintln!(
            "oer-image-linker: a static in a zeroed region must start as all zero bytes \
             (`oer_portable_memory::zeroed_static!`)"
        );
        return 1;
    }
    match link(
        parent,
        clock,
        fs,
        &mut arguments,
        &sections,
        handed.spec.as_deref(),
        |arguments| run_linker(parent, arguments),
    ) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("oer-image-linker: {error}");
            1
        }
    }
}

fn link(
    parent: Parent,
    clock: &Rc<dyn Clock>,
    fs: &dyn FileSystem,
    arguments: &mut Vec<OsString>,
    sections: &[InputSection],
    spec: Option<&Path>,
    mut run_linker: impl FnMut(&[OsString]) -> i32,
) -> crate::Result<i32> {
    crate::codegen::linker_arguments(arguments)?;
    if !uses_runtime_script(arguments) {
        return Ok(run_linker(arguments));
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
    let mut inputs = oer_tools_os_durable::inputs::Inputs::tracked();
    let spec = strict::Spec::read(fs, spec_path, &mut inputs)?;
    // The analysis-only first ELF reserves the policy's placeholder without guards.
    // The final link supplies the guards the stack policy and the image chose.
    let profile = oer_tools_chip_profile::Profile::load_with_inputs(
        &oer_tools_os_durable::Host,
        &spec.root,
        &spec.chip,
        &mut inputs,
    )?;
    if let Some(interrupts) = &profile.facts.interrupts {
        for hart in &interrupts.harts {
            arguments.push(format!("--defsym=__runtime_cpu{hart}_irq_stack_guard_bytes=0").into());
        }
    }
    let directory = spec_path
        .parent()
        .ok_or("image linker specification has no directory")?;
    let output = output_file(arguments).ok_or("runtime link has no -o output ELF")?;
    // A previous build's fragments must never affect the first pass. The
    // hot levels the image takes are its choice, the same in both passes.
    write_over(fs, &directory.join(strict::FRAGMENT), b"")?;
    write_over(
        fs,
        &directory.join(hot::FRAGMENT),
        hot::fragment(spec.hot).as_bytes(),
    )?;
    arguments.push("-L".into());
    arguments.push(directory.into());
    let code = run_linker(arguments);
    if code != 0 {
        return Ok(code);
    }
    let placement = strict::analyze(parent, clock, &spec, &output, sections, &mut inputs)?;
    if !placement.functions.is_empty()
        || !placement.irq_stacks.is_empty()
        || !placement.task_stacks.is_empty()
    {
        write_over(
            fs,
            &directory.join(strict::FRAGMENT),
            placement.fragment().as_bytes(),
        )?;
        for allocation in &placement.irq_stacks {
            set_defsym(
                arguments,
                &format!("__runtime_cpu{}_irq_stack_guard_bytes", allocation.hart),
                allocation.guard_bytes,
            );
            set_defsym(
                arguments,
                &format!("IRQ_STACK_HART{}_BYTES", allocation.hart),
                allocation.bytes,
            );
            set_defsym(
                arguments,
                &format!(
                    "__runtime_cpu{}_irq_stack_sized_from_bound",
                    allocation.hart
                ),
                u32::from(allocation.from_bound),
            );
        }
        for task_stack in &placement.task_stacks {
            set_defsym(
                arguments,
                &format!("TASK_STACK_HART{}_BYTES", task_stack.hart),
                task_stack.bytes,
            );
        }
        let code = run_linker(arguments);
        if code != 0 {
            return Ok(code);
        }
    }
    strict::verify(parent, clock, &spec, &output, &placement, &mut inputs)?;
    strict::save(fs, placement, directory, &output, inputs)?;
    Ok(0)
}

/// Write `bytes` as the file `path` in `fs`, in place of one already there
/// (as `std::fs::write`, with a new file for the old one's name).
fn write_over(fs: &dyn FileSystem, path: &Path, bytes: &[u8]) -> crate::Result<()> {
    match fs.remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            return Err(format!("{}: {error}", path.display()).into());
        }
        _ => {}
    }
    fs.create_new(path, oer_tools_os_durable::NEW_FILE_MODE)?
        .write_all(bytes)
        .map_err(|error| format!("{}: {error}", path.display()).into())
}

fn set_defsym(arguments: &mut Vec<OsString>, name: &str, value: u32) {
    let prefix = format!("--defsym={name}=");
    arguments.retain(|argument| {
        !argument
            .to_str()
            .is_some_and(|text| text.starts_with(&prefix))
    });
    arguments.push(format!("{prefix}{value}").into());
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
        if script.is_some_and(|path| std::path::Path::new(path).ends_with("runtime/link.x")) {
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
/// a thin archive and LLVM bitcode are refused by name; see
/// [`inspect_inputs`].
pub fn check_inputs(
    fs: &dyn FileSystem,
    arguments: &[OsString],
    zeroed: &[String],
) -> Result<Vec<InitializedZeroSection>, String> {
    inspect_inputs(fs, arguments, zeroed).map(|inspection| inspection.violations)
}

/// What the link check read from the link's inputs.
#[derive(Default)]
struct Inspection {
    violations: Vec<InitializedZeroSection>,
    sections: Vec<InputSection>,
    /// Each input that is no ELF object, named with what lld does with it.
    notes: Vec<String>,
}

/// Every input of the link, checked: an ELF object's sections are read, an
/// input that is no ELF is noted (lld reads it as a linker script), and an
/// input the check cannot read is refused by name with its reason.
fn inspect_inputs(
    fs: &dyn FileSystem,
    arguments: &[OsString],
    zeroed: &[String],
) -> Result<Inspection, String> {
    let mut inspection = Inspection::default();
    for input in inputs(fs, arguments) {
        let data = fs
            .read(&input)
            .map_err(|error| format!("cannot read {}: {error}", input.display()))?;
        check_file(&input.display().to_string(), &data, zeroed, &mut inspection)?;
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
    inspection: &mut Inspection,
) -> Result<(), String> {
    let objects = oer_tools_analysis_elf::objects(data)
        .map_err(|error| format!("cannot read the archive {name}: {error}"))?;
    for object in objects {
        match object {
            Ok(object) => {
                let (shown, selector) = if object.member.is_empty() {
                    (name.to_owned(), name.to_owned())
                } else {
                    (
                        format!("{name}({})", object.member),
                        format!("{name}:{}", object.member),
                    )
                };
                check_object(&shown, &selector, &object.elf, zeroed, inspection)?;
            }
            Err(not) => {
                let shown = if not.member.is_empty() {
                    name.to_owned()
                } else {
                    format!("{name}({})", not.member)
                };
                match not.reason {
                    Reason::NotElf if not.member.is_empty() => inspection
                        .notes
                        .push(format!("{shown}: not ELF, lld reads it as a linker script")),
                    Reason::NotElf => inspection.notes.push(format!(
                        "{shown}: not ELF, no object lld takes from the archive"
                    )),
                    Reason::Bitcode(_)
                    | Reason::Thin
                    | Reason::Malformed(_)
                    | Reason::Unreadable(_) => {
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

fn check_object(
    name: &str,
    selector: &str,
    file: &oer_tools_analysis_elf::Elf<'_>,
    zeroed: &[String],
    inspection: &mut Inspection,
) -> Result<(), String> {
    for section in file.sections() {
        if section.executable && section.size > 0 {
            inspection.sections.push(InputSection {
                file: selector.to_owned(),
                index: section.index,
                name: section.name.to_owned(),
                size: section.size,
                symbols: file
                    .symbols()
                    .filter(|symbol| symbol.defined && symbol.section == Some(section.index))
                    .map(|symbol| symbol.name.to_owned())
                    .filter(|name| !name.is_empty() && !name.starts_with('$'))
                    .collect(),
            });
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
            .count() as u64;
        if nonzero_bytes == 0 && relocations == 0 {
            continue;
        }
        let symbols = file
            .symbols()
            .filter(|symbol| symbol.section == Some(section.index))
            .map(|symbol| symbol.name.to_owned())
            .filter(|symbol| !symbol.is_empty() && !symbol.starts_with('$'))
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
