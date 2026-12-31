//! The runtime's memory copy call sites as the record holds them: every
//! direct call or tail jump into `memcpy` or `memmove`, its bytes where
//! they are exact, the roots that reach it, whether it repeats or lies in
//! hot code, and its source ([`Copies::render`]). A report: it decides
//! nothing.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Constant copies of at least this many bytes are listed one by one.
pub const REPORT_BYTES: u32 = 128;

/// Sites of a constant size of at least this many bytes, and variable ones,
/// are listed one by one when they repeat or lie in hot code.
pub const MARKED_BYTES: u32 = 64;

/// Sites are listed one by one when their nearest loop, or their nearest
/// hot function, lies at most this many calls above them.
pub const NEAREST_CALLS: u32 = 1;

/// One ELF's copy sites, with the copy entries' code.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Copies {
    /// The copy entries' code.
    pub entries: Vec<Code>,
    /// The labels of the analysed roots; none when none were.
    pub roots: Option<Vec<String>>,
    /// The largest copy of a constant size that a function a root reaches may make, in octets
    /// (`max_copy_bytes` of the stack policy).
    pub limit: u32,
    pub sites: Vec<CopySite>,
    /// The longest path of each root that has one (`runtime-stretches.txt`),
    /// by the copies on it.
    pub paths: Vec<CopyPath>,
}

/// The copies on one root's longest path, from its entry to its return, each
/// loop passed once.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CopyPath {
    pub root: String,
    pub passes: Vec<Pass>,
}

/// How often a longest path passes one site of [`Copies::sites`].
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Pass {
    pub site: u32,
    pub passes: u64,
}

/// A copy on a root's longest path as two builds know it: its sites of one
/// caller, size and source line together.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct PathCopy<'c> {
    pub root: &'c str,
    /// None where the size is not told.
    pub bytes: Option<u32>,
    /// The caller, a generic one by its definition alone.
    pub caller: String,
    /// The line the copy stands for, innermost, or nothing.
    pub line: &'c str,
}

impl PathCopy<'_> {
    /// Its size for a reader.
    pub fn size(&self) -> String {
        self.bytes
            .map_or_else(|| "variable".to_owned(), |bytes| bytes.to_string())
    }
}

/// A function's code range and name.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Code {
    pub name: String,
    pub address: u32,
    pub size: u32,
}

/// A function by its name and address.
#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Function {
    pub name: String,
    pub address: u32,
}

/// One copy site.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CopySite {
    pub site: u32,
    /// The address the call returns to, the interrupted `ra` of a sample
    /// in the entry; none for a tail jump.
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

/// Whether a site lies on a path that repeats.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Repeated {
    /// In the loop headed at `head` of `function`, `calls` calls above the
    /// site: 0 in the site's own function. The nearest loop.
    Yes {
        function: Function,
        head: u32,
        calls: u32,
    },
    /// In no loop of the graphs of its function and of its callers.
    No,
    /// In no loop the graphs show, but `function`, `calls` calls above the
    /// site, has an indirect jump the analysis did not follow.
    Unknown { function: Function, calls: u32 },
}

/// The nearest function in the hot code on a site's way up: its own, at
/// `calls` 0, or a caller's.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Hot {
    pub function: Function,
    pub calls: u32,
}

impl CopySite {
    /// Whether its nearest loop, or its nearest hot function, lies at most
    /// [`NEAREST_CALLS`] calls above it.
    fn near(&self) -> bool {
        let repeated = match &self.repeated {
            Repeated::Yes { calls, .. } | Repeated::Unknown { calls, .. } => {
                *calls <= NEAREST_CALLS
            }
            Repeated::No => false,
        };
        repeated
            || self
                .hot
                .as_ref()
                .is_some_and(|hot| hot.calls <= NEAREST_CALLS)
    }
}

/// A caller of variable-size copies by its name and address.
type Caller<'a> = (&'a str, u32);

/// One root's (or no root's) share of the sites.
#[derive(Default)]
struct Totals {
    sites: usize,
    constant: usize,
    constant_bytes: u64,
    variable: usize,
}

impl Totals {
    fn add(&mut self, site: &CopySite) {
        self.sites = self.sites.saturating_add(1);
        match site.bytes {
            Some(bytes) => {
                self.constant = self.constant.saturating_add(1);
                self.constant_bytes = self.constant_bytes.saturating_add(u64::from(bytes));
            }
            None => self.variable = self.variable.saturating_add(1),
        }
    }
}

impl Copies {
    /// The copies on the longest paths, each with how many times its path
    /// passes it.
    pub fn on_paths(&self) -> BTreeMap<PathCopy<'_>, u64> {
        let sites: BTreeMap<u32, &CopySite> =
            self.sites.iter().map(|site| (site.site, site)).collect();
        let mut found: BTreeMap<PathCopy<'_>, u64> = BTreeMap::new();
        for path in &self.paths {
            for &Pass { site, passes } in &path.passes {
                let Some(site) = sites.get(&site) else {
                    continue;
                };
                let count = found
                    .entry(PathCopy {
                        root: &path.root,
                        bytes: site.bytes,
                        caller: crate::generics::definition(&site.caller.name)
                            .unwrap_or_else(|| site.caller.name.clone()),
                        line: site.source.first().map_or("", String::as_str),
                    })
                    .or_default();
                *count = count.saturating_add(passes);
            }
        }
        found
    }

    /// The longest paths' part of the text report.
    fn render_paths(&self, out: &mut String) {
        push_line!(
            out,
            "\non the longest path of each root, each loop passed once (runtime-stretches.txt): how often the path passes a copy, not how often one runs"
        );
        let found = self.on_paths();
        for path in &self.paths {
            let mut rows: Vec<(&PathCopy<'_>, u64)> = found
                .iter()
                .filter(|(copy, _)| copy.root == path.root)
                .map(|(copy, &passes)| (copy, passes))
                .collect();
            rows.sort_by(|a, b| {
                b.1.cmp(&a.1)
                    .then(b.0.bytes.cmp(&a.0.bytes))
                    .then(a.0.cmp(b.0))
            });
            let passes = rows
                .iter()
                .fold(0_u64, |sum, (_, passes)| sum.saturating_add(*passes));
            let octets = rows.iter().fold(0_u64, |sum, (copy, passes)| {
                sum.saturating_add(u64::from(copy.bytes.unwrap_or(0)).saturating_mul(*passes))
            });
            push_line!(
                out,
                "{}: {passes} passes, {octets} B of a known size (passes, bytes, caller, source):",
                path.root
            );
            for (copy, passes) in rows {
                push_line!(
                    out,
                    "{passes}\t{}\t{}\t{}",
                    copy.size(),
                    copy.caller,
                    copy.line
                );
            }
        }
    }

    /// The roots column of a site's line: the labels, `-` for none, `?`
    /// when the roots were not analysed.
    fn roots_column(&self, site: &CopySite) -> String {
        match &self.roots {
            None => "?".to_owned(),
            Some(_) if site.roots.is_empty() => "-".to_owned(),
            Some(_) => site.roots.join(","),
        }
    }

    /// The text report.
    pub fn render(&self) -> String {
        let sites = &self.sites;
        let mut listed: Vec<&CopySite> = sites
            .iter()
            .filter(|site| site.bytes.is_some_and(|bytes| bytes >= REPORT_BYTES))
            .collect();
        listed.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.site.cmp(&b.site)));
        let small = sites
            .iter()
            .filter(|site| site.bytes.is_some_and(|bytes| bytes < REPORT_BYTES))
            .count();
        let mut variable: BTreeMap<Caller<'_>, (usize, &CopySite)> = BTreeMap::new();
        for site in sites.iter().filter(|site| site.bytes.is_none()) {
            let entry = variable
                .entry((site.caller.name.as_str(), site.caller.address))
                .or_insert((0, site));
            entry.0 = entry.0.saturating_add(1);
        }
        let listed_bytes = listed
            .iter()
            .filter_map(|site| site.bytes)
            .fold(0_u64, |sum, bytes| sum.saturating_add(u64::from(bytes)));
        let mut out = String::new();
        push_line!(
            out,
            "memory copy call sites in the machine code (memcpy, memmove)"
        );
        push_line!(
            out,
            "sites\t{}\nconstant >= {REPORT_BYTES} B\t{} ({listed_bytes} B in all)\nconstant < {REPORT_BYTES} B\t{small}\nvariable\t{}",
            sites.len(),
            listed.len(),
            sites
                .len()
                .saturating_sub(listed.len())
                .saturating_sub(small),
        );
        match &self.roots {
            None => push_line!(out, "\nroots: not analysed"),
            Some(roots) => {
                push_line!(
                    out,
                    "\nby root (sites its bound reaches; constant bytes summed once per site):\nroot\tsites\tconstant\tconstant B\tvariable"
                );
                let mut unreached = Totals::default();
                let mut totals: Vec<Totals> = roots.iter().map(|_| Totals::default()).collect();
                for site in sites {
                    for (root, totals) in roots.iter().zip(&mut totals) {
                        if site.roots.contains(root) {
                            totals.add(site);
                        }
                    }
                    if site.roots.is_empty() {
                        unreached.add(site);
                    }
                }
                for (label, totals) in roots
                    .iter()
                    .map(String::as_str)
                    .zip(&totals)
                    .chain([("-", &unreached)])
                {
                    push_line!(
                        out,
                        "{label}\t{}\t{}\t{}\t{}",
                        totals.sites,
                        totals.constant,
                        totals.constant_bytes,
                        totals.variable
                    );
                }
            }
        }
        push_line!(
            out,
            "\nconstant >= {REPORT_BYTES} B (bytes, site, caller, roots, source innermost first):"
        );
        for site in listed {
            push_line!(
                out,
                "{}\t{:#010x}\t{}\t{}\t{}",
                site.bytes.unwrap_or_default(),
                site.site,
                site.caller.name,
                self.roots_column(site),
                site.source.join(" <- "),
            );
        }
        let mut variable: Vec<(Caller<'_>, (usize, &CopySite))> = variable.into_iter().collect();
        variable.sort_by(|a, b| b.1.0.cmp(&a.1.0).then_with(|| a.0.cmp(&b.0)));
        push_line!(out, "\nvariable size (sites, caller, roots):");
        for ((caller, _), (count, site)) in variable {
            push_line!(out, "{count}\t{caller}\t{}", self.roots_column(site));
        }
        let mut marked: Vec<&CopySite> = sites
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
        push_line!(
            out,
            "\nrepeated or hot at most {NEAREST_CALLS} calls above, constant >= {MARKED_BYTES} B or variable (bytes, site, caller, nearest loop and calls above, hot function and calls above, roots, source innermost first):"
        );
        for site in marked {
            let repeated = match &site.repeated {
                Repeated::Yes {
                    function,
                    head,
                    calls,
                } => format!("loop {}@{head:#010x} +{calls}", function.name),
                Repeated::No => "-".to_owned(),
                Repeated::Unknown { function, calls } => {
                    format!("unknown {} +{calls}", function.name)
                }
            };
            let hot = site.hot.as_ref().map_or_else(
                || "-".to_owned(),
                |hot| format!("hot {} +{}", hot.function.name, hot.calls),
            );
            push_line!(
                out,
                "{}\t{:#010x}\t{}\t{repeated}\t{hot}\t{}\t{}",
                site.bytes
                    .map_or_else(|| "variable".to_owned(), |bytes| bytes.to_string()),
                site.site,
                site.caller.name,
                self.roots_column(site),
                site.source.join(" <- "),
            );
        }
        self.render_paths(&mut out);
        out
    }
}
