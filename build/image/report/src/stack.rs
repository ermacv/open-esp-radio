//! The stacks of an image as its record holds them: each stack's profile,
//! the recorded frames against the move limit, the reachability of the
//! observed functions over the stack bounds, and the task stacks' report.
//! Each part prints its text report ([`Profiles::render`],
//! [`Frames::render`], [`Reachability::render`], [`MainStacks::render`]).

use serde::{Deserialize, Serialize};

/// The profiles of the roots of one stack report: for each, what makes up
/// its bound.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Profiles {
    /// How near the bound, in per cent, a chain's functions are costed.
    pub near_percent: u64,
    pub roots: Vec<RootProfile>,
}

/// One root's profile.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum RootProfile {
    Read {
        label: String,
        bound: u64,
        proven: bool,
        installed: u64,
        worst: ChainRecord,
        costs: Vec<Cost>,
        next: Vec<NextRecord>,
        shares: Vec<ShareRecord>,
    },
    Differs {
        label: String,
        bound: u64,
        found: u64,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ChainRecord {
    pub depth: u64,
    pub steps: Vec<StepRecord>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StepRecord {
    pub function: String,
    pub address: u32,
    pub frame: u64,
    pub entry: u64,
    pub recursion: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Cost {
    pub function: String,
    pub address: u32,
    pub frame: u64,
    pub cost: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NextRecord {
    pub avoided: String,
    pub unavoidable: Vec<String>,
    /// The chain that avoids it; none where every chain passes it.
    pub chain: Option<ChainRecord>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ShareRecord {
    pub percent: u64,
    pub chains: u64,
    pub at_least: bool,
}

impl Profiles {
    /// The text of the profiles.
    pub fn render(&self) -> String {
        let near_percent = self.near_percent;
        let mut out = String::from(
            "stack profiles: what makes up each bound, read over the bound's call graph; \
             decides nothing\n",
        );
        for profile in &self.roots {
            match profile {
                RootProfile::Differs {
                    label,
                    bound,
                    found,
                } => {
                    push_line!(
                        out,
                        "\n{label}: the profile's worst chain reaches {found} bytes, the bound \
                         {bound}: no profile"
                    );
                }
                RootProfile::Read {
                    label,
                    bound,
                    proven,
                    installed,
                    worst,
                    costs,
                    next,
                    shares,
                } => {
                    let state = if *proven { "proven" } else { "partial + ?" };
                    push_line!(out, "\n{label}: {bound} bytes, {state}");
                    if *installed != 0 {
                        push_line!(out, "  installed trap entries on top: {installed} bytes");
                    }
                    push_line!(
                        out,
                        "  worst chain (frame, depth at entry, depth at its deepest):"
                    );
                    render_steps(&mut out, worst);
                    push_line!(
                        out,
                        "  cost (the bound less the bound with that frame zero), functions of the \
                         chains within {near_percent} % of the bound:"
                    );
                    for cost in costs {
                        push_line!(
                            out,
                            "    {:>7} {:>7} {}",
                            cost.cost,
                            cost.frame,
                            cost.function
                        );
                    }
                    for (index, next) in next.iter().enumerate() {
                        let rank = if index == 0 { "second" } else { "third" };
                        for unavoidable in &next.unavoidable {
                            push_line!(out, "  every chain passes {unavoidable}");
                        }
                        match &next.chain {
                            Some(found) => {
                                push_line!(
                                    out,
                                    "  {rank} chain, avoiding {}: {} bytes",
                                    next.avoided,
                                    found.depth
                                );
                                render_steps(&mut out, found);
                            }
                            None => {
                                push_line!(out, "  {rank} chain: none avoids the frames above");
                            }
                        }
                    }
                    push_line!(out, "  root-to-leaf chains reaching a share of the bound:");
                    for share in shares {
                        let at_least = if share.at_least { "at least " } else { "" };
                        push_line!(
                            out,
                            "    {:>3} %  {at_least}{}",
                            share.percent,
                            share.chains
                        );
                    }
                }
            }
        }
        out
    }
}

fn render_steps(out: &mut String, chain: &ChainRecord) {
    for step in &chain.steps {
        let mark = if step.recursion {
            " (unfolded recursion)"
        } else {
            ""
        };
        push_line!(
            out,
            "    {:>7} {:>7} {:>7} {}{mark}",
            step.frame,
            step.entry,
            step.entry.saturating_add(step.frame),
            step.function
        );
    }
}

/// One ELF's recorded frames against the move limit and the frame
/// exceptions its policy declares.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Frames {
    /// The move limit, in bytes.
    pub limit: u64,
    /// The functions with a compiler frame record.
    pub recorded: usize,
    /// Each recorded frame of at least [`LISTED_FRAME_BYTES`] or above the
    /// limit, largest first.
    pub listed: Vec<Frame>,
    /// Each exception that names one implementation with a frame record,
    /// with that frame.
    pub exceptions: Vec<Excepted>,
    /// What is wrong in the declarations: an exception that names no
    /// function or several, has no frame record, is stale or repeats one.
    pub errors: Vec<String>,
}

/// Recorded frames of at least this many bytes are listed, whether or not
/// they are above the move limit.
pub const LISTED_FRAME_BYTES: u64 = 1024;

/// A recorded frame of at least [`LISTED_FRAME_BYTES`] or above the move
/// limit.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    pub function: String,
    pub bytes: u64,
    /// Whether an exception of the policy names it.
    pub excepted: bool,
}

/// A frame exception and the frame it excepts.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Excepted {
    pub function: String,
    pub ceiling_bytes: u64,
    pub reason: String,
    pub bytes: u64,
}

impl Frames {
    /// The frames check: an oversized frame or one above its exception's
    /// ceiling is a warning; a wrong declaration fails it.
    ///
    /// # Errors
    ///
    /// The declarations' errors, a line each.
    pub fn check(&self) -> Result<Vec<String>, String> {
        let mut warnings = Vec::new();
        for frame in self.above() {
            if !frame.excepted {
                warnings.push(format!(
                    "frame `{}` is {} bytes, above the {}-byte move limit",
                    frame.function, frame.bytes, self.limit
                ));
            }
        }
        for exception in &self.exceptions {
            if exception.bytes > exception.ceiling_bytes {
                warnings.push(format!(
                    "frame `{}` is {} bytes, above its exception ceiling of {} bytes",
                    exception.function, exception.bytes, exception.ceiling_bytes
                ));
            }
        }
        if self.errors.is_empty() {
            Ok(warnings)
        } else {
            Err(self.errors.join("\n"))
        }
    }

    /// The listed frames above the limit.
    pub fn above(&self) -> impl Iterator<Item = &Frame> {
        self.listed.iter().filter(|frame| frame.bytes > self.limit)
    }

    /// The text: the listed frames, the exceptions with their spare bytes,
    /// the declarations' errors and the check's lines.
    pub fn render(&self) -> String {
        let mut out = format!(
            "Function frames (bytes): limit {}, recorded {}, of at least {LISTED_FRAME_BYTES} {}, above limit {}\nframe\tstatus\tfunction\n",
            self.limit,
            self.recorded,
            self.listed
                .iter()
                .filter(|frame| frame.bytes >= LISTED_FRAME_BYTES)
                .count(),
            self.above().count()
        );
        for frame in &self.listed {
            let status = if frame.bytes <= self.limit {
                "within limit"
            } else if frame.excepted {
                "exception"
            } else {
                "over limit"
            };
            push_line!(out, "{}\t{status}\t{}", frame.bytes, frame.function);
        }
        out.push_str("\nFrame exceptions (bytes)\nframe\tceiling\tspare\tfunction\treason\n");
        for exception in &self.exceptions {
            // Two u64s' difference always fits an i128.
            let spare =
                i128::from(exception.ceiling_bytes).saturating_sub(i128::from(exception.bytes));
            push_line!(
                out,
                "{}\t{}\t{spare}\t{}\t{}",
                exception.bytes,
                exception.ceiling_bytes,
                exception.function,
                exception.reason
            );
        }
        for error in &self.errors {
            push_line!(out, "error: {error}");
        }
        match self.check() {
            Ok(warnings) => {
                for warning in warnings {
                    push_line!(out, "warning: {warning}");
                }
            }
            Err(error) => {
                push_line!(out, "failed: {error}");
            }
        }
        out
    }
}

/// The reachability of the observed functions over the stack bounds of one
/// report's roots.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Reachability {
    /// The analysis' resources, as JSON.
    pub analysis_resources: String,
    /// Each linked implementation the selectors match, by address.
    pub observed: Vec<Observed>,
    /// The selectors that match no linked function.
    pub unmatched: Vec<String>,
    pub roots: Vec<ReachedRoot>,
    /// Why some roots are not reported, where the report says so.
    pub omitted: Vec<String>,
}

/// A linked implementation the observed selectors match.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Observed {
    pub address: u32,
    /// Its names that a selector matches.
    pub aliases: Vec<String>,
}

/// One root: its bound's entry, which observed functions it reaches and
/// how, its holes and assumptions.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReachedRoot {
    pub label: String,
    pub entry: u32,
    pub entry_function: String,
    /// The first-discovery path to each observed function the bound
    /// reaches, by its address.
    pub witnesses: Vec<Witness>,
    /// Each unresolved site of the bound.
    pub holes: Vec<Hole>,
    pub assumptions: Vec<String>,
}

/// The first-discovery path from the root to an observed function.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Witness {
    pub target: u32,
    pub steps: Vec<WitnessStep>,
}

/// One call of a witness: the caller, the call's site, and the callee.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WitnessStep {
    pub caller: u32,
    pub site: u32,
    pub callee: u32,
    pub callee_function: String,
}

/// An unresolved site of a bound.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Hole {
    /// Its address; none for a hole of the whole image.
    pub site: Option<u32>,
    pub reason: String,
    pub function: String,
}

impl Reachability {
    /// The text: the header, then each root.
    pub fn render(&self) -> String {
        let mut out = format!(
            "analysis_resources: {}\n\
            Reachability over the existing resolved stack bounds (report only)\n\
            Witnesses follow first-discovery parents; they are not shortest paths.\n\
            Unmatched selectors have no linked function entry; inlined bodies are not separate entries.\n\
            observed linked implementations: {}; unmatched selectors: {}\n\
            \n",
            self.analysis_resources,
            self.observed.len(),
            self.unmatched.len()
        );
        for root in &self.roots {
            self.render_root(&mut out, root);
        }
        for omitted in &self.omitted {
            push_line!(out, "{omitted}");
        }
        out
    }

    fn render_root(&self, out: &mut String, root: &ReachedRoot) {
        let verdict = |reached: bool| {
            if reached {
                "reachable"
            } else if root.holes.is_empty() {
                "proven-unreachable"
            } else {
                "unknown"
            }
        };
        push_line!(
            out,
            "root\t{}\tverdict={}\tpaths={}\tholes={}\tentry={:#010x} {}",
            root.label,
            verdict(!root.witnesses.is_empty()),
            root.witnesses.len(),
            root.holes.len(),
            root.entry,
            root.entry_function
        );
        for observed in &self.observed {
            let witness = root
                .witnesses
                .iter()
                .find(|witness| witness.target == observed.address);
            push_line!(
                out,
                "  {}\t{:#010x}\t{}",
                verdict(witness.is_some()),
                observed.address,
                observed.aliases.join(" | ")
            );
            if let Some(witness) = witness {
                push_line!(
                    out,
                    "    witness: {:#010x} {}",
                    root.entry,
                    root.entry_function
                );
                for step in &witness.steps {
                    push_line!(
                        out,
                        "      {:#010x} --{:#010x}--> {:#010x} {}",
                        step.caller,
                        step.site,
                        step.callee,
                        step.callee_function
                    );
                }
            }
        }
        for pattern in &self.unmatched {
            push_line!(out, "  {}\tlinked=0\tselector={pattern}", verdict(false));
        }
        // Root holes apply to every unknown target; print the full list once.
        for hole in &root.holes {
            push_line!(
                out,
                "  hole\t{}\t{}\t{}",
                place(hole.site),
                hole.reason,
                hole.function
            );
        }
        for assumption in &root.assumptions {
            push_line!(out, "  assumption\t{assumption}");
        }
        out.push('\n');
    }
}

/// The task stacks' report of one ELF: the analysis' coverage of frames,
/// what it read of the image's declarations, and each stack's bound against
/// its storage.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MainStacks {
    /// The analysis' resources, as JSON.
    pub analysis_resources: String,
    /// Functions whose expressions met the analysis' limit.
    pub expression_limited_functions: usize,
    /// The trap entries the analysis read, as it states them.
    pub traps: String,
    pub declared_roots: Vec<DeclaredRoot>,
    pub layout_bounds: Vec<LayoutBound>,
    /// Calls without a body anywhere, counted by kind.
    pub bodiless: Vec<Bodiless>,
    /// The compiler facts' refusals, each with what it names.
    pub refusals: Vec<String>,
    pub coverage: Coverage,
    pub stacks: Vec<MainStack>,
    /// The verified jump into stage two that ends the bootstrap stack's
    /// path, where there is one.
    pub handoff: Option<Handoff>,
    /// Where each hart's task stack's size came from, where the link says.
    pub allocations: Vec<Allocated>,
}

/// A root the image declares, installed where its kind says.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DeclaredRoot {
    pub address: u32,
    pub kind: String,
    pub symbol: String,
}

/// A bound of the layout, by its symbol.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LayoutBound {
    pub symbol: String,
    pub address: u32,
}

/// Calls without a body anywhere, of one kind.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Bodiless {
    pub kind: String,
    pub count: usize,
}

/// The frame records of the image's functions, and the reviews of those
/// without one.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Coverage {
    /// Functions of the image, aliases counted once.
    pub functions: usize,
    /// Of those, the ones with a frame record.
    pub measured: usize,
    pub reviewed: Vec<Reviewed>,
    /// Each unmeasured alias without exactly one review.
    pub unreviewed: Vec<String>,
}

/// An unmeasured function and the category of the review that explains it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Reviewed {
    pub address: u32,
    pub name: String,
    pub category: String,
}

/// One task stack: its root's bound against its storage.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MainStack {
    pub name: String,
    pub root: String,
    /// The storage symbol, or the bottom and top symbols.
    pub storage: String,
    pub capacity: u64,
    pub minimum_free_bytes: u64,
    pub depth: Depth,
    pub assumptions: Vec<Assumption>,
    /// The deepest path, root first.
    pub path: Vec<PathStep>,
    /// Each unresolved site the root reaches.
    pub unresolved: Vec<Unresolved>,
    /// How many sites are unresolved for each reason.
    pub reasons: Vec<ReasonCount>,
}

/// A bound's depth: a number, or the part proven where a hole may reach
/// deeper.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "state", content = "bytes")]
pub enum Depth {
    Bound(u64),
    Partial(u64),
}

/// What a bound with a number rests on.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Assumption {
    /// Its short name.
    pub name: String,
    pub description: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PathStep {
    pub frame: u64,
    pub function: String,
}

/// An unresolved site, the function that holds it and what resolving it
/// needs.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Unresolved {
    pub reason: String,
    /// Its address; none for a hole of the whole image.
    pub site: Option<u32>,
    pub function: String,
    pub needs: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReasonCount {
    pub reason: String,
    pub count: usize,
}

/// The verified end of a bootstrap stack path: the stage-two entry and the
/// jumps to it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Handoff {
    pub symbol: String,
    pub entry: u32,
    pub sites: Vec<HandoffSite>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HandoffSite {
    pub site: u32,
    pub function: String,
}

/// A task stack's allocation and where its size came from.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Allocated {
    pub stack: String,
    pub bytes: u64,
    pub source: String,
}

impl MainStack {
    /// The bound's state: `proven`, `conditional (…)` or `partial`.
    pub fn state(&self) -> String {
        match self.depth {
            Depth::Partial(_) => "partial".to_owned(),
            Depth::Bound(_) if self.assumptions.is_empty() => "proven".to_owned(),
            Depth::Bound(_) => format!(
                "conditional ({})",
                self.assumptions
                    .iter()
                    .map(|assumption| assumption.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }

    /// This stack's section of the report.
    pub fn render(&self) -> String {
        let mut out = String::new();
        let budget = self.capacity.saturating_sub(self.minimum_free_bytes);
        let (bytes, used) = match self.depth {
            Depth::Bound(bytes) => (bytes.to_string(), bytes),
            Depth::Partial(partial) => (format!("{partial} + ?"), partial),
        };
        let state = self.state();
        let headroom = match budget.checked_sub(used) {
            Some(headroom) => format!("{headroom} bytes of headroom"),
            None => format!("{} bytes over", used.saturating_sub(budget)),
        };
        push_line!(
            out,
            "{}: `{}` needs {bytes} bytes, {state}; budget {budget} bytes ({} bytes of {} \
             less {} bytes free), {headroom}",
            self.name,
            self.root,
            self.capacity,
            self.storage,
            self.minimum_free_bytes
        );
        for assumption in &self.assumptions {
            push_line!(out, "  assumes {}", assumption.description);
        }
        push_line!(out, "  deepest path:");
        for step in &self.path {
            push_line!(out, "    {:>6} {}", step.frame, step.function);
        }
        if !self.unresolved.is_empty() {
            let reasons = self
                .reasons
                .iter()
                .map(|reason| format!("{} {}", reason.count, reason.reason))
                .collect::<Vec<_>>()
                .join(", ");
            push_line!(
                out,
                "  unresolved: {} ({reasons}); a hole may reach deeper",
                self.unresolved.len()
            );
            for unresolved in &self.unresolved {
                push_line!(
                    out,
                    "    {} {} (needs: {})",
                    unresolved.reason,
                    located(unresolved.site, &unresolved.function),
                    unresolved.needs
                );
            }
        }
        out
    }
}

impl MainStacks {
    /// The coverage and each stack's bound, budget, headroom, deepest path
    /// and unresolved sites.
    pub fn render(&self) -> String {
        let mut out = format!("analysis_resources: {}\n", self.analysis_resources);
        if self.expression_limited_functions != 0 {
            push_line!(
                out,
                "expression limits: {} functions",
                self.expression_limited_functions
            );
        }
        push_line!(out, "{}", self.traps);
        push_line!(
            out,
            "declared roots: {} installed where their kinds say",
            self.declared_roots.len()
        );
        for root in &self.declared_roots {
            push_line!(
                out,
                "  {:#010x} {} {}",
                root.address,
                root.kind,
                root.symbol
            );
        }
        push_line!(out, "layout bounds: {}", self.layout_bounds.len());
        for bound in &self.layout_bounds {
            push_line!(out, "  {:#010x} {}", bound.address, bound.symbol);
        }
        push_line!(
            out,
            "calls without a body anywhere (counted, no code): {}",
            self.bodiless
                .iter()
                .map(|bodiless| format!("{} {}", bodiless.kind, bodiless.count))
                .collect::<Vec<_>>()
                .join(", ")
        );
        push_line!(out, "compiler facts' refusals: {}", self.refusals.len());
        for refusal in &self.refusals {
            push_line!(out, "  {refusal}");
        }
        let coverage = &self.coverage;
        push_line!(
            out,
            "frame coverage: {} of {} functions have a compiler frame record; {} reviewed, {} \
             unreviewed",
            coverage.measured,
            coverage.functions,
            coverage.reviewed.len(),
            coverage.unreviewed.len()
        );
        for reviewed in &coverage.reviewed {
            push_line!(
                out,
                "  reviewed {} {:#010x} {}",
                reviewed.category,
                reviewed.address,
                reviewed.name
            );
        }
        for problem in &coverage.unreviewed {
            push_line!(out, "  unreviewed {problem}");
        }
        for stack in &self.stacks {
            out.push_str(&stack.render());
        }
        if let Some(handoff) = &self.handoff {
            push_line!(
                out,
                "path end: stage-two entry `{}` ({:#010x}); it installs its stack pointer before \
                 any stack access",
                handoff.symbol,
                handoff.entry
            );
            for site in &handoff.sites {
                push_line!(out, "  jump at {:#010x} in {}", site.site, site.function);
            }
        }
        for allocated in &self.allocations {
            push_line!(
                out,
                "{}: {} bytes allocated from {}",
                allocated.stack,
                allocated.bytes,
                allocated.source
            );
        }
        out
    }
}

/// Where a hole lies, as a report prints it: its address, or the image.
pub fn place(site: Option<u32>) -> String {
    site.map_or_else(|| "the image".to_owned(), |site| format!("{site:#010x}"))
}

/// Where a hole lies in a sentence: at its address in its function, or in
/// the image.
pub fn located(site: Option<u32>, function: &str) -> String {
    site.map_or_else(
        || "in the image".to_owned(),
        |site| format!("at {site:#010x} in {function}"),
    )
}

#[cfg(test)]
mod tests;
