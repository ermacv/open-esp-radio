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
//! never how often. Of all this one thing is a check ([`held`]): no copy of a
//! constant size above the policy's limit in a function a root reaches.
//!
//! The record's part ([`oer_build_image_report::copies::Copies`]) holds
//! every site with its return address, its caller's code range and its
//! roots, and the copy entries' code ranges, and prints the report.

use oer_portable_values_address_space::{Address, Image as Space, Offset};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

use oer_build_image_report::copies as recorded;
pub use oer_build_image_report::copies::{MARKED_BYTES, NEAREST_CALLS, REPORT_BYTES};

use oer_build_image_stack::{Analysis, Reason, Resolutions, TransferKind};

use crate::Result;
use crate::panics::Root;

/// The largest copies of a constant size the check of `copies` admits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits<'a> {
    /// In any function a root reaches.
    pub any: u32,
    /// In a function that a root of `interrupts` reaches: its frame lies on a
    /// hart's interrupt stack, which is SRAM for good.
    pub interrupt: u32,
    /// The labels of the roots on the interrupt stacks: each hart's levels, its
    /// handlers and its exception.
    pub interrupts: &'a [String],
}

impl Limits<'_> {
    /// The limit of a site by the roots that reach it, and its name in the policy.
    fn of(&self, site: &recorded::CopySite) -> (u32, &'static str) {
        if site.roots.iter().any(|root| self.interrupts.contains(root)) {
            (self.interrupt.min(self.any), "max_interrupt_copy_bytes")
        } else {
            (self.any, "max_copy_bytes")
        }
    }
}

/// The check of `copies`: no site copies a constant size above its limit
/// ([`Limits`]) in a function a root reaches. What is larger is a state moved,
/// built in a frame and written to its place. A size the analysis does not know
/// exactly, and a copy the source writes as a loop, are no such site.
///
/// # Errors
///
/// Each such site, largest first, with its size, the limit it is above, its
/// function, its source innermost first and the roots that reach it.
pub fn held(copies: &recorded::Copies, limits: &Limits<'_>) -> Result<()> {
    let mut above: Vec<(u32, (u32, &str), &recorded::CopySite)> = copies
        .sites
        .iter()
        .filter(|site| !site.roots.is_empty())
        .filter_map(|site| {
            let limit = limits.of(site);
            Some((site.bytes.filter(|bytes| *bytes > limit.0)?, limit, site))
        })
        .collect();
    if above.is_empty() {
        return Ok(());
    }
    above.sort_by_key(|&(bytes, _, site)| (std::cmp::Reverse(bytes), site.site));
    let sites: Vec<String> = above
        .into_iter()
        .map(|(bytes, (limit, policy), site)| {
            format!(
                "  {bytes} bytes in {} at {:#010x}, above {limit} (`{policy}`), reached from {}\n    {}",
                site.caller.name,
                site.site,
                site.roots.join(", "),
                site.source.join(" <- ")
            )
        })
        .collect();
    Err(format!(
        "copies above their limit: each is a state moved; build it where it stays and lend it \
         from there:\n{}",
        sites.join("\n")
    )
    .into())
}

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
    pub caller: Address<Space>,
    pub site: Address<Space>,
    pub entry: Address<Space>,
    pub bytes: Option<Offset>,
    /// A tail jump: the entry returns to the caller's caller.
    pub tail: bool,
    pub repeated: Repeated,
    pub hot: Option<Hot>,
}

/// Whether a site lies on a path that repeats.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Repeated {
    /// In the loop headed at `head` of `function`, `calls` calls above the
    /// site: 0 in the site's own function. The nearest loop: no other is
    /// fewer calls above it.
    Yes {
        function: Address<Space>,
        head: Address<Space>,
        calls: u32,
    },
    /// In no loop of the graphs of its function and of its callers.
    No,
    /// In no loop the graphs show, but `function`, `calls` calls above the
    /// site, has an indirect jump the analysis did not follow: its graph
    /// may lack the edge that closes a loop.
    Unknown {
        function: Address<Space>,
        calls: u32,
    },
}

/// The nearest function in the hot code on a site's way up: its own, at
/// `calls` 0, or a caller's.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Hot {
    pub function: Address<Space>,
    pub calls: u32,
}

/// The image's calls as the stack analysis knows them, by callee, and the
/// functions with an indirect jump it did not follow.
/// A function and an instruction site in it.
type Place = (Address<Space>, Address<Space>);

struct Calls {
    /// The innermost loop's head around each call or tail jump, by its
    /// function and site; none where it lies in no loop. Computed once
    /// for every transfer, before any walk asks.
    heads: BTreeMap<Place, Option<Address<Space>>>,
    /// Each callee's callers, with the site of each call or tail jump.
    callers: BTreeMap<Address<Space>, Vec<Place>>,
    /// Functions whose own graph may lack edges.
    open: BTreeSet<Address<Space>>,
    /// The functions some root reaches; `None` when the roots were not
    /// analysed, and every caller counts.
    reached: Option<BTreeSet<Address<Space>>>,
}

impl Calls {
    /// The calls of `analysis`: its resolved transfers, and the targets
    /// `resolutions` give the others. A transfer of neither, a jump, leaves
    /// its function open, as a jump through `t0` that is no return does.
    fn new(analysis: &Analysis, resolutions: &Resolutions, roots: Option<&[Root]>) -> Self {
        let mut callers: BTreeMap<Address<Space>, Vec<Place>> = BTreeMap::new();
        let mut open = BTreeSet::new();
        let mut heads = BTreeMap::new();
        for (&caller, facts) in &analysis.functions {
            for transfer in &facts.transfers {
                heads.insert((caller, transfer.site), facts.loop_head(transfer.site));
                let targets: Vec<Address<Space>> = match transfer.target {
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
            heads,
            callers,
            open,
            reached,
        }
    }

    /// The callers of `function` on a way from a root, with their sites.
    fn of(
        &self,
        function: Address<Space>,
    ) -> impl Iterator<Item = (Address<Space>, Address<Space>)> + '_ {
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
    fn up(
        &self,
        caller: Address<Space>,
        site: Address<Space>,
    ) -> impl Iterator<Item = (Address<Space>, Address<Space>, u32)> + '_ {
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
    fn repeated(&self, caller: Address<Space>, site: Address<Space>) -> Repeated {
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
            let head = self.heads.get(&(function, at)).copied().flatten();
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
    fn hot(
        &self,
        caller: Address<Space>,
        site: Address<Space>,
        hot: &[(Address<Space>, Address<Space>)],
    ) -> Option<Hot> {
        // No hot code: no walk up finds any.
        if hot.is_empty() {
            return None;
        }
        self.up(caller, site)
            .find(|&(function, ..)| {
                hot.iter()
                    .any(|&(start, end)| (start..end).contains(&function))
            })
            .map(|(function, _, calls)| Hot { function, calls })
    }
}

/// The copy sites in every function of `image` that is not itself a copy
/// entry, each marked over the calls of the roots of `roots` (every
/// caller's when `None`) and the hot code `hot`.
pub fn sites(
    image: &crate::stack::Image,
    hot: &[(Address<Space>, Address<Space>)],
    roots: Option<&[Root]>,
) -> Vec<Site> {
    let (analysis, names) = (&image.analysis, &image.names);
    let calls = Calls::new(analysis, &image.resolutions, roots);
    let entry = |address: Address<Space>| names.any(address, copy_entry);
    let mut sites = Vec::new();
    for (&caller, facts) in &analysis.functions {
        if entry(caller) {
            continue;
        }
        for transfer in &facts.transfers {
            let Some(target) = transfer.target.filter(|&target| entry(target)) else {
                continue;
            };
            // The value analysis records exact arguments at the direct calls that
            // it reached. The stretch of code before a transfer gives them at a tail
            // jump, which keeps the caller's arguments, and behind a jump that the
            // analysis could not follow.
            let call = transfer.kind == TransferKind::Call;
            let bytes = facts
                .call_arguments
                .get(&transfer.site)
                .and_then(|arguments| arguments[2])
                .or_else(|| {
                    facts
                        .stretch_arguments
                        .get(&transfer.site)
                        .and_then(|arguments| arguments[2])
                })
                .map(Offset::new);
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
    fn locate(&self, address: Address<Space>) -> Vec<String>;
}

impl Locate for oer_analysis_elf::dwarf::Symbolizer {
    fn locate(&self, address: Address<Space>) -> Vec<String> {
        self.frames(address)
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
fn reaching(roots: &[Root], caller: Address<Space>) -> Vec<String> {
    roots
        .iter()
        .filter(|root| root.reached.contains(&caller))
        .map(|root| root.label.clone())
        .collect()
}

/// The source of a site: the workspace's frames, `core` and dependency
/// frames only where none is the workspace's, at most [`FRAMES`].
fn source(locate: &impl Locate, site: Address<Space>, root: &Path) -> Vec<String> {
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

/// The length of the instruction at `address` in an executable segment
/// of `elf`.
fn instruction_length(
    elf: &oer_analysis_elf::Executable<'_>,
    address: Address<Space>,
) -> Option<u32> {
    let half = elf
        .segments()
        .filter(|segment| segment.executable)
        .find_map(|segment| segment.bytes(u64::from(address.get()), 2))?;
    let length = oer_analysis_riscv_decode::length(*half.first()?).ok()?;
    u32::try_from(length.bytes()).ok()
}

/// The record's part of the sites of `image`.
pub fn copies(
    image: &crate::stack::Image,
    sites: &[Site],
    locate: &impl Locate,
    root: &Path,
    roots: Option<&[Root]>,
) -> Result<recorded::Copies> {
    let elf = oer_analysis_elf::Executable::read(&image.elf)?;
    let code = |address: Address<Space>| recorded::Code {
        name: image.names.label(address).map_or_else(
            || format!("{address:#010x}"),
            |name| strip_hash(name).to_owned(),
        ),
        address: address.get(),
        size: image
            .analysis
            .functions
            .get(&address)
            .map_or(0, |facts| facts.function.size.get()),
    };
    let named = |address: Address<Space>| recorded::Function {
        name: code(address).name,
        address: address.get(),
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
        .map(|site| recorded::CopySite {
            site: site.site.get(),
            returns: (!site.tail)
                .then(|| instruction_length(&elf, site.site))
                .flatten()
                .and_then(|length| site.site.get().checked_add(length)),
            entry: code(site.entry).name,
            caller: code(site.caller),
            bytes: site.bytes.map(Offset::get),
            source: source(locate, site.site, root),
            roots: roots.map_or_else(Vec::new, |roots| reaching(roots, site.caller)),
            repeated: match site.repeated {
                Repeated::Yes {
                    function,
                    head,
                    calls,
                } => recorded::Repeated::Yes {
                    function: named(function),
                    head: head.get(),
                    calls,
                },
                Repeated::No => recorded::Repeated::No,
                Repeated::Unknown { function, calls } => recorded::Repeated::Unknown {
                    function: named(function),
                    calls,
                },
            },
            hot: site.hot.map(|hot| recorded::Hot {
                function: named(hot.function),
                calls: hot.calls,
            }),
        })
        .collect();
    Ok(recorded::Copies {
        entries,
        roots: roots.map(|roots| roots.iter().map(|root| root.label.clone()).collect()),
        sites,
        paths: Vec::new(),
    })
}

/// The copies on the longest path of each of `entries`, a label and a
/// function: `sites` are the image's.
fn paths(
    image: &crate::stack::Image,
    sites: &[Site],
    entries: &[(String, Address<Space>)],
) -> Vec<recorded::CopyPath> {
    let copying: BTreeSet<Address<Space>> = sites.iter().map(|site| site.site).collect();
    entries
        .iter()
        .map(|(label, entry)| recorded::CopyPath {
            root: label.clone(),
            passes: image
                .analysis
                .stretch(*entry, &image.resolutions)
                .calls
                .into_iter()
                .filter(|(site, _)| copying.contains(site))
                .map(|(site, passes)| recorded::Pass {
                    site: site.get(),
                    passes,
                })
                .collect(),
        })
        .collect()
}

/// The record's part of `image`'s copy sites, naming the roots of `roots`
/// that reach each site; `None` when the roots were not analysed. `entries`
/// are the roots whose longest path is read, each with its label.
pub(crate) fn part(
    image: &crate::stack::Image,
    root: &Path,
    roots: Option<&[Root]>,
    entries: &[(String, Address<Space>)],
) -> Result<recorded::Copies> {
    let symbolizer = oer_analysis_elf::dwarf::Symbolizer::shared(image.elf.clone())?;
    let hot = crate::sections::hot_code(&oer_analysis_elf::Executable::read(&image.elf)?);
    let sites = sites(image, &hot, roots);
    let mut found = copies(image, &sites, &symbolizer, root, roots)?;
    found.paths = paths(image, &sites, entries);
    Ok(found)
}

#[cfg(test)]
mod tests;
