//! The copy report: every direct call or tail jump into a memory copy
//! entry ([`copy_entry`]) in the final machine code, with the byte count
//! the caller passes in `a2` where the value analysis gives it exactly,
//! and the roots of the panic check that reach it.
//!
//! The compiler's `large-assignments` lint and the large-values report see
//! MIR values only; LLVM creates further copies (by-value arguments,
//! returns, spills of aggregates) that only the machine code shows. This
//! report reads that code: each site is named by its caller and by the
//! DWARF inline chain at the call, innermost first, so a copy inlined from
//! another crate names where it came from. Sites of a constant size of at
//! least [`REPORT_BYTES`] are listed one by one, largest first; constant
//! smaller ones are counted; variable ones are listed per caller. Each
//! listed site and caller names the roots (each hart's task entry and task
//! roots, each interrupt level and exception) whose bound reaches its
//! caller, and each root has its totals.
//!
//! Each site carries two marks ([`Repeated`], [`Hot`]): whether it lies on
//! a path that repeats, in a loop of its own function's graph or called
//! from inside a loop of a caller on the way from a root, with the nearest
//! such loop; and whether its function or such a caller lies in the hot
//! code, the sections `.hot.text` and `.hot.<N>.text` by their addresses.
//! The sites of a constant size of at least [`MARKED_BYTES`], and the
//! variable ones, whose nearest loop or hot function lies at most
//! [`NEAREST_CALLS`] calls above them are listed one by one. How often
//! a site runs is not known statically: a mark says where it may repeat,
//! never how often. The report decides nothing: it is not a check and fails
//! no build.
//!
//! [`RUNTIME_JSON`] holds every site with its return address, its caller's
//! code range and its roots, and the copy entries' code ranges, for a host
//! program that weights the sites by a PC profile ([`read`]).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::path::Path;

use oer_tools_image_stack::{Analysis, Reason, Resolutions, TransferKind};
use serde::{Deserialize, Serialize};

use crate::Result;
use crate::panics::Root;

/// The runtime ELF's copy report.
pub const RUNTIME_REPORT: &str = "runtime-copies.txt";
/// The runtime ELF's copy sites, machine-readable ([`Copies`]).
pub const RUNTIME_JSON: &str = "runtime-copies.json";
/// The version of [`Copies`] that [`read`] accepts.
pub const SCHEMA: u32 = 2;

/// Constant copies of at least this many bytes are listed one by one.
pub const REPORT_BYTES: u32 = 512;

/// Sites of a constant size of at least this many bytes, and variable ones,
/// are listed one by one when they are [`Repeated`] or [`Hot`].
pub const MARKED_BYTES: u32 = 64;

/// Sites are listed one by one when their nearest loop, or their nearest
/// hot function, lies at most this many calls above them.
pub const NEAREST_CALLS: u32 = 1;

/// Inline frames printed for each listed site.
const FRAMES: usize = 4;

/// The demangled memory copy entries: `compiler_builtins`' and their C
/// symbols.
pub fn copy_entry(name: &str) -> bool {
    let name = strip_hash(name);
    matches!(
        name,
        "memcpy" | "memmove" | "compiler_builtins::mem::memcpy" | "compiler_builtins::mem::memmove"
    )
}

/// `name` without a legacy-mangling `::h<16 hex>` suffix.
fn strip_hash(name: &str) -> &str {
    match name.rsplit_once("::h") {
        Some((head, hash)) if hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()) => {
            head
        }
        _ => name,
    }
}

/// One copy site: a call or tail jump at `site` in `caller` into `entry`,
/// copying `bytes` where `a2` is exact there.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Site {
    pub caller: u32,
    pub site: u32,
    pub entry: u32,
    pub bytes: Option<u32>,
    /// A tail jump: the entry returns to the caller's caller.
    pub tail: bool,
    pub repeated: Repeated,
    pub hot: Option<Hot>,
}

impl Site {
    /// Whether its nearest loop, or its nearest hot function, lies at most
    /// [`NEAREST_CALLS`] calls above it.
    fn near(&self) -> bool {
        let repeated = match self.repeated {
            Repeated::Yes { calls, .. } | Repeated::Unknown { calls, .. } => calls <= NEAREST_CALLS,
            Repeated::No => false,
        };
        repeated || self.hot.is_some_and(|hot| hot.calls <= NEAREST_CALLS)
    }
}

/// Whether a site lies on a path that repeats.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Repeated {
    /// In the loop headed at `head` of `function`, `calls` calls above the
    /// site: 0 in the site's own function. The nearest loop: no other is
    /// fewer calls above it.
    Yes {
        function: u32,
        head: u32,
        calls: u32,
    },
    /// In no loop of the graphs of its function and of its callers.
    No,
    /// In no loop the graphs show, but `function`, `calls` calls above the
    /// site, has an indirect jump the analysis did not follow: its graph
    /// may lack the edge that closes a loop.
    Unknown { function: u32, calls: u32 },
}

/// The nearest function in the hot code on a site's way up: its own, at
/// `calls` 0, or a caller's.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct Hot {
    pub function: u32,
    pub calls: u32,
}

/// The image's calls as the stack analysis knows them, by callee, and the
/// functions with an indirect jump it did not follow.
struct Calls<'a> {
    analysis: &'a Analysis,
    /// Each callee's callers, with the site of each call or tail jump.
    callers: BTreeMap<u32, Vec<(u32, u32)>>,
    /// Functions whose own graph may lack edges.
    open: BTreeSet<u32>,
    /// The functions some root reaches; `None` when the roots were not
    /// analysed, and every caller counts.
    reached: Option<BTreeSet<u32>>,
}

impl<'a> Calls<'a> {
    /// The calls of `analysis`: its resolved transfers, and the targets
    /// `resolutions` give the others. A transfer of neither, a jump, leaves
    /// its function open, as a jump through `t0` that is no return does.
    fn new(analysis: &'a Analysis, resolutions: &Resolutions, roots: Option<&[Root]>) -> Self {
        let mut callers: BTreeMap<u32, Vec<(u32, u32)>> = BTreeMap::new();
        let mut open = BTreeSet::new();
        for (&caller, facts) in &analysis.functions {
            for transfer in &facts.transfers {
                let targets: Vec<u32> = match transfer.target {
                    Some(target) => vec![target],
                    None => resolutions
                        .get(transfer.site)
                        .filter(|resolution| resolution.resolves())
                        .map(|resolution| resolution.targets.iter().copied().collect())
                        .unwrap_or_default(),
                };
                if targets.is_empty() && transfer.kind == TransferKind::Tail {
                    open.insert(caller);
                }
                for target in targets {
                    callers
                        .entry(target)
                        .or_default()
                        .push((caller, transfer.site));
                }
            }
            if facts
                .holes
                .iter()
                .any(|(_, reason)| *reason == Reason::IndirectJump)
            {
                open.insert(caller);
            }
        }
        let reached = roots.map(|roots| {
            roots
                .iter()
                .flat_map(|root| root.reached.iter().copied())
                .collect()
        });
        Self {
            analysis,
            callers,
            open,
            reached,
        }
    }

    /// The callers of `function` on a way from a root, with their sites.
    fn of(&self, function: u32) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.callers
            .get(&function)
            .into_iter()
            .flatten()
            .copied()
            .filter(|(caller, _)| {
                self.reached
                    .as_ref()
                    .is_none_or(|reached| reached.contains(caller))
            })
    }

    /// The places above `site` in `caller`, nearest first: each function
    /// with the place in it on the way and the calls between them. A place
    /// is visited once.
    fn up(&self, caller: u32, site: u32) -> impl Iterator<Item = (u32, u32, u32)> + '_ {
        let mut queue = VecDeque::from([(caller, site, 0u32)]);
        let mut seen = BTreeSet::from([(caller, site)]);
        std::iter::from_fn(move || {
            let (function, at, calls) = queue.pop_front()?;
            for (above, call) in self.of(function) {
                if seen.insert((above, call)) {
                    queue.push_back((above, call, calls.saturating_add(1)));
                }
            }
            Some((function, at, calls))
        })
    }

    /// Whether `site` in `caller` lies on a path that repeats.
    fn repeated(&self, caller: u32, site: u32) -> Repeated {
        let mut nearest: Option<Repeated> = None;
        let mut unknown = None;
        // Unlike `up`, the walk goes on only past places in no loop: a loop
        // found is the nearest on its way.
        let mut queue = VecDeque::from([(caller, site, 0u32)]);
        let mut seen = BTreeSet::from([(caller, site)]);
        while let Some((function, at, calls)) = queue.pop_front() {
            if let Some(Repeated::Yes { calls: found, .. }) = nearest
                && calls > found
            {
                break;
            }
            let head = self
                .analysis
                .functions
                .get(&function)
                .and_then(|facts| facts.loop_head(at));
            if let Some(head) = head {
                let found = Repeated::Yes {
                    function,
                    head,
                    calls,
                };
                nearest = Some(nearest.map_or(found, |known| known.min(found)));
                continue;
            }
            if unknown.is_none() && self.open.contains(&function) {
                unknown = Some(Repeated::Unknown { function, calls });
            }
            for (above, call) in self.of(function) {
                if seen.insert((above, call)) {
                    queue.push_back((above, call, calls.saturating_add(1)));
                }
            }
        }
        nearest.or(unknown).unwrap_or(Repeated::No)
    }

    /// The nearest function in `hot` on the way up from `site` in `caller`.
    fn hot(&self, caller: u32, site: u32, hot: &[(u32, u32)]) -> Option<Hot> {
        self.up(caller, site)
            .find(|&(function, ..)| {
                hot.iter()
                    .any(|&(start, end)| (start..end).contains(&function))
            })
            .map(|(function, _, calls)| Hot { function, calls })
    }
}

/// The address ranges of `elf`'s hot code: its executable sections
/// `.hot.text` and `.hot.<N>.text`.
pub fn hot_code(elf: &oer_tools_analysis_elf::Executable<'_>) -> Vec<(u32, u32)> {
    elf.sections()
        .filter(|section| section.executable && section.allocated && hot_section(section.name))
        .filter_map(|section| {
            let start = u32::try_from(section.address).ok()?;
            let end = start.checked_add(u32::try_from(section.size).ok()?)?;
            Some((start, end))
        })
        .collect()
}

/// `.hot.text` or `.hot.<N>.text`.
fn hot_section(name: &str) -> bool {
    match name
        .strip_prefix(".hot.")
        .and_then(|rest| rest.strip_suffix("text"))
    {
        Some("") => true,
        Some(level) => level
            .strip_suffix('.')
            .is_some_and(|level| !level.is_empty() && level.bytes().all(|b| b.is_ascii_digit())),
        None => false,
    }
}

/// The copy sites in every function of `image` that is not itself a copy
/// entry, each marked over the calls of the roots of `roots` (every
/// caller's when `None`) and the hot code `hot`.
pub fn sites(image: &crate::stack::Image, hot: &[(u32, u32)], roots: Option<&[Root]>) -> Vec<Site> {
    let (analysis, names) = (&image.analysis, &image.names);
    let calls = Calls::new(analysis, &image.resolutions, roots);
    let entry = |address: u32| names.any(address, copy_entry);
    let mut sites = Vec::new();
    for (&caller, facts) in &analysis.functions {
        if entry(caller) {
            continue;
        }
        for transfer in &facts.transfers {
            let Some(target) = transfer.target.filter(|&target| entry(target)) else {
                continue;
            };
            // A tail jump keeps the caller's arguments too; the value
            // analysis records exact ones at direct calls.
            let call = transfer.kind == TransferKind::Call;
            let bytes = call
                .then(|| facts.call_arguments.get(&transfer.site))
                .flatten()
                .and_then(|arguments| arguments[2]);
            sites.push(Site {
                caller,
                site: transfer.site,
                entry: target,
                bytes,
                tail: !call,
                repeated: calls.repeated(caller, transfer.site),
                hot: calls.hot(caller, transfer.site, hot),
            });
        }
    }
    sites
}

/// Where a site's source is: the inline chain at an address, innermost
/// first, each `file:line` relative to the workspace root when under it.
pub trait Locate {
    fn locate(&self, address: u32) -> Vec<String>;
}

impl Locate for oer_tools_analysis_elf::dwarf::Symbolizer {
    fn locate(&self, address: u32) -> Vec<String> {
        self.frames(u64::from(address))
            .map(|frames| {
                frames
                    .into_iter()
                    .map(|frame| match (frame.file, frame.line) {
                        (Some(file), Some(line)) => format!("{file}:{line}"),
                        (Some(file), None) => file,
                        _ => frame.function.unwrap_or_else(|| "?".to_owned()),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// The labels of the roots of `roots` whose bound reaches `caller`.
fn reaching(roots: &[Root], caller: u32) -> Vec<String> {
    roots
        .iter()
        .filter(|root| root.reached.contains(&caller))
        .map(|root| root.label.clone())
        .collect()
}

/// The roots column of a line: the labels, `-` for none, `?` when the
/// roots were not analysed.
fn roots_column(roots: Option<&[Root]>, caller: u32) -> String {
    match roots {
        None => "?".to_owned(),
        Some(roots) => {
            let labels = reaching(roots, caller);
            if labels.is_empty() {
                "-".to_owned()
            } else {
                labels.join(",")
            }
        }
    }
}

/// The source of a site: the workspace's frames, `core` and dependency
/// frames only where none is the workspace's, at most [`FRAMES`].
fn source(locate: &impl Locate, site: u32, root: &Path) -> Vec<String> {
    let root = format!("{}/", root.display());
    let frames: Vec<String> = locate.locate(site);
    let own: Vec<String> = frames
        .iter()
        .filter_map(|frame| frame.strip_prefix(&root))
        .take(FRAMES)
        .map(str::to_owned)
        .collect();
    if own.is_empty() {
        frames.into_iter().take(FRAMES).collect()
    } else {
        own
    }
}

/// One root's (or no root's) share of the sites.
#[derive(Default)]
struct Totals {
    sites: usize,
    constant: usize,
    constant_bytes: u64,
    variable: usize,
}

impl Totals {
    fn add(&mut self, site: &Site) {
        self.sites += 1;
        match site.bytes {
            Some(bytes) => {
                self.constant += 1;
                self.constant_bytes += u64::from(bytes);
            }
            None => self.variable += 1,
        }
    }
}

/// The report over `sites`, naming functions from `names` and sources
/// through `locate`, with paths shown relative to `root`, and the roots
/// of `roots` that reach each site; `None` when the roots were not
/// analysed.
pub fn render(
    sites: &[Site],
    names: &crate::stack::Names,
    locate: &impl Locate,
    root: &Path,
    roots: Option<&[Root]>,
) -> String {
    let name = |address: u32| {
        names.label(address).map_or_else(
            || format!("{address:#010x}"),
            |name| strip_hash(name).to_owned(),
        )
    };
    let mut listed: Vec<&Site> = sites
        .iter()
        .filter(|site| site.bytes.is_some_and(|bytes| bytes >= REPORT_BYTES))
        .collect();
    listed.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.site.cmp(&b.site)));
    let small = sites
        .iter()
        .filter(|site| site.bytes.is_some_and(|bytes| bytes < REPORT_BYTES))
        .count();
    let mut variable: BTreeMap<(String, u32), usize> = BTreeMap::new();
    for site in sites.iter().filter(|site| site.bytes.is_none()) {
        *variable
            .entry((name(site.caller), site.caller))
            .or_default() += 1;
    }
    let listed_bytes: u64 = listed
        .iter()
        .filter_map(|site| site.bytes)
        .map(u64::from)
        .sum();
    let mut out = String::new();
    let _ = writeln!(
        out,
        "memory copy call sites in the machine code (memcpy, memmove)"
    );
    let _ = writeln!(
        out,
        "sites\t{}\nconstant >= {REPORT_BYTES} B\t{} ({listed_bytes} B in all)\nconstant < {REPORT_BYTES} B\t{small}\nvariable\t{}",
        sites.len(),
        listed.len(),
        sites.len() - listed.len() - small,
    );
    match roots {
        None => {
            let _ = writeln!(out, "\nroots: not analysed");
        }
        Some(roots) => {
            let _ = writeln!(
                out,
                "\nby root (sites its bound reaches; constant bytes summed once per site):\nroot\tsites\tconstant\tconstant B\tvariable"
            );
            let mut unreached = Totals::default();
            let mut totals: Vec<Totals> = roots.iter().map(|_| Totals::default()).collect();
            for site in sites {
                let mut any = false;
                for (root, totals) in roots.iter().zip(&mut totals) {
                    if root.reached.contains(&site.caller) {
                        totals.add(site);
                        any = true;
                    }
                }
                if !any {
                    unreached.add(site);
                }
            }
            for (label, totals) in roots
                .iter()
                .map(|root| root.label.as_str())
                .zip(&totals)
                .chain([("-", &unreached)])
            {
                let _ = writeln!(
                    out,
                    "{label}\t{}\t{}\t{}\t{}",
                    totals.sites, totals.constant, totals.constant_bytes, totals.variable
                );
            }
        }
    }
    let _ = writeln!(
        out,
        "\nconstant >= {REPORT_BYTES} B (bytes, site, caller, roots, source innermost first):"
    );
    for site in listed {
        let _ = writeln!(
            out,
            "{}\t{:#010x}\t{}\t{}\t{}",
            site.bytes.unwrap_or_default(),
            site.site,
            name(site.caller),
            roots_column(roots, site.caller),
            source(locate, site.site, root).join(" <- "),
        );
    }
    let mut variable: Vec<((String, u32), usize)> = variable.into_iter().collect();
    variable.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let _ = writeln!(out, "\nvariable size (sites, caller, roots):");
    for ((caller, address), count) in variable {
        let _ = writeln!(out, "{count}\t{caller}\t{}", roots_column(roots, address));
    }
    let mut marked: Vec<&Site> = sites
        .iter()
        .filter(|site| site.bytes.is_none_or(|bytes| bytes >= MARKED_BYTES))
        .filter(|site| site.near())
        .collect();
    // Largest first, the variable ones last.
    marked.sort_by(|a, b| {
        b.bytes
            .is_some()
            .cmp(&a.bytes.is_some())
            .then(b.bytes.cmp(&a.bytes))
            .then(a.site.cmp(&b.site))
    });
    let _ = writeln!(
        out,
        "\nrepeated or hot at most {NEAREST_CALLS} calls above, constant >= {MARKED_BYTES} B or variable (bytes, site, caller, nearest loop and calls above, hot function and calls above, roots, source innermost first):"
    );
    for site in marked {
        let repeated = match site.repeated {
            Repeated::Yes {
                function,
                head,
                calls,
            } => format!("loop {}@{head:#010x} +{calls}", name(function)),
            Repeated::No => "-".to_owned(),
            Repeated::Unknown { function, calls } => {
                format!("unknown {} +{calls}", name(function))
            }
        };
        let hot = site.hot.map_or_else(
            || "-".to_owned(),
            |hot| format!("hot {} +{}", name(hot.function), hot.calls),
        );
        let _ = writeln!(
            out,
            "{}\t{:#010x}\t{}\t{repeated}\t{hot}\t{}\t{}",
            site.bytes
                .map_or_else(|| "variable".to_owned(), |bytes| bytes.to_string()),
            site.site,
            name(site.caller),
            roots_column(roots, site.caller),
            source(locate, site.site, root).join(" <- "),
        );
    }
    out
}

/// A function's code range and name.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Code {
    pub name: String,
    pub address: u32,
    pub size: u32,
}

impl Code {
    /// Whether `address` lies in the code.
    pub fn contains(&self, address: u32) -> bool {
        address
            .checked_sub(self.address)
            .is_some_and(|offset| offset < self.size)
    }
}

/// One copy site of [`Copies`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CopySite {
    pub site: u32,
    /// The address the call returns to, the interrupted `ra` of a sample
    /// in the entry; `None` for a tail jump.
    pub returns: Option<u32>,
    /// The copy entry's name.
    pub entry: String,
    pub caller: Code,
    /// The bytes copied, where the value analysis gives `a2` exactly.
    pub bytes: Option<u32>,
    /// The inline chain at the site, innermost first.
    pub source: Vec<String>,
    /// The labels of the roots whose bound reaches the caller.
    pub roots: Vec<String>,
    pub repeated: Repeated,
    pub hot: Option<Hot>,
}

/// An ELF's copy sites: [`RUNTIME_JSON`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Copies {
    pub schema: u32,
    /// The copy entries' code.
    pub entries: Vec<Code>,
    /// The labels of the analysed roots; `None` when none were.
    pub roots: Option<Vec<String>>,
    pub sites: Vec<CopySite>,
}

/// The length of the instruction at `address` in an executable segment
/// of `elf`.
fn instruction_length(elf: &oer_tools_analysis_elf::Executable<'_>, address: u32) -> Option<u32> {
    let half = elf
        .segments()
        .filter(|segment| segment.executable)
        .find_map(|segment| segment.bytes(u64::from(address), 2))?;
    let length = oer_tools_analysis_riscv_decode::length(*half.first()?).ok()?;
    u32::try_from(length.bytes()).ok()
}

/// The machine-readable sites of `image`.
pub fn copies(
    image: &crate::stack::Image,
    sites: &[Site],
    locate: &impl Locate,
    root: &Path,
    roots: Option<&[Root]>,
) -> Result<Copies> {
    let elf = oer_tools_analysis_elf::Executable::read(&image.elf)?;
    let code = |address: u32| Code {
        name: image.names.label(address).map_or_else(
            || format!("{address:#010x}"),
            |name| strip_hash(name).to_owned(),
        ),
        address,
        size: image
            .analysis
            .functions
            .get(&address)
            .map_or(0, |facts| facts.function.size),
    };
    let entries = sites
        .iter()
        .map(|site| site.entry)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .map(code)
        .collect();
    let sites = sites
        .iter()
        .map(|site| CopySite {
            site: site.site,
            returns: (!site.tail)
                .then(|| instruction_length(&elf, site.site))
                .flatten()
                .and_then(|length| site.site.checked_add(length)),
            entry: code(site.entry).name,
            caller: code(site.caller),
            bytes: site.bytes,
            source: source(locate, site.site, root),
            roots: roots.map_or_else(Vec::new, |roots| reaching(roots, site.caller)),
            repeated: site.repeated,
            hot: site.hot,
        })
        .collect();
    Ok(Copies {
        schema: SCHEMA,
        entries,
        roots: roots.map(|roots| roots.iter().map(|root| root.label.clone()).collect()),
        sites,
    })
}

/// Write the reports of `image` into `output`, naming the roots of `roots`
/// that reach each site; `None` when the roots were not analysed.
pub(crate) fn write(
    fs: &dyn oer_tools_os_durable::FileSystem,
    image: &crate::stack::Image,
    root: &Path,
    output: &Path,
    roots: Option<&[Root]>,
) -> Result<()> {
    let symbolizer = oer_tools_analysis_elf::dwarf::Symbolizer::shared(image.elf.clone())?;
    let hot = hot_code(&oer_tools_analysis_elf::Executable::read(&image.elf)?);
    let sites = sites(image, &hot, roots);
    crate::write_over(
        fs,
        output.join(RUNTIME_REPORT),
        render(&sites, &image.names, &symbolizer, root, roots),
    )?;
    let copies = copies(image, &sites, &symbolizer, root, roots)?;
    crate::write_over(
        fs,
        output.join(RUNTIME_JSON),
        serde_json::to_vec_pretty(&copies)?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;
