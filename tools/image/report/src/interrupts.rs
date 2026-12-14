//! The interrupt stacks and the interrupt code's placement, as the record
//! holds them: each hart's bound, its levels and their paths, the classes
//! of the table's entries, what the handler code does
//! ([`InterruptStack::render`]); the cached handler code and data, the SRAM
//! and what the image linker placed ([`InterruptPlacement::render`]).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::hot::Place;

/// The listed items of a kind the interrupt stack's report prints at most.
pub const SHOWN: usize = 10;

/// A count of bytes, or why there is none.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Measured {
    Bytes(u64),
    Unknown(String),
}

impl Measured {
    fn text(&self) -> String {
        match self {
            Self::Bytes(bytes) => bytes.to_string(),
            Self::Unknown(why) => why.clone(),
        }
    }
}

/// A bound in bytes, or the part of it known.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Depth {
    Bound(u64),
    Partial(u64),
}

impl Depth {
    fn text(self) -> String {
        match self {
            Self::Bound(bytes) => bytes.to_string(),
            Self::Partial(bytes) => format!("{bytes} + ?"),
        }
    }
}

/// The interrupt stacks of the runtime.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InterruptStack {
    /// The analysis' resources, as JSON.
    pub analysis_resources: String,
    /// The trap entries the analysis read, as it states them.
    pub traps: String,
    /// Functions whose expressions met the analysis' limit.
    pub expression_limited_functions: usize,
    pub allocations: Vec<Allocation>,
    pub guards: Vec<Guard>,
    pub level_writers: LevelWriters,
    pub classes: Classes,
    pub handler_code: HandlerCode,
    pub code: CodeSummary,
    /// The cached data and the SRAM, where the placement was measured; none
    /// where the stacks are reported alone (the image linker's report, a
    /// refusal's text).
    pub data: Option<DataSummary>,
    /// The strict handler paths into cached memory.
    pub cached_paths: Vec<CachedPath>,
    /// The panic path's functions in cached memory.
    pub panic_code_cached: Vec<String>,
    /// The hardware and terminal code's static references into cached
    /// memory.
    pub terminal_data: Vec<TerminalReference>,
    pub harts: Vec<Hart>,
    /// What the image linker placed; none where the stacks are reported
    /// alone.
    pub linked: Option<Linked>,
}

/// One hart's interrupt stack allocation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "row", deny_unknown_fields)]
pub enum Allocation {
    /// Its guard could not be known.
    Unknown { core: u32, error: String },
    Allocated {
        core: u32,
        bound: Depth,
        /// The margin added to the bound; none where the sum overflows.
        margin: Option<u64>,
        margin_percent: u32,
        guard: u32,
        allocated: Measured,
        source: String,
    },
}

/// One hart's guard against its exception entry and largest frame.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "row", deny_unknown_fields)]
pub enum Guard {
    /// The image declines the hart's guard, and what it loses.
    Declined { core: u32, loss: String },
    /// Its guard could not be known.
    Unknown { core: u32, error: String },
    Measured {
        core: u32,
        guard: u32,
        exception: Depth,
        /// The largest frame and its function; none where no frame is known.
        largest: Option<(u64, String)>,
        /// The functions whose frame is unknown.
        unknown: Vec<String>,
    },
}

/// Whether every CLIC level and route writer runs where it may.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "levels", deny_unknown_fields)]
pub enum LevelWriters {
    Checked,
    /// Not checked, and why.
    NotChecked {
        problems: Vec<String>,
    },
}

/// The table's entries by class, and what breaches a class.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Classes {
    pub entries: Vec<ClassEntry>,
    pub misplaced: Vec<String>,
    pub hardware: Vec<Breach>,
    pub strict_data: Vec<StrictData>,
    /// Each context's calls into the panic machinery from strict code.
    pub panics: Vec<ContextPanics>,
}

/// A table entry with a handler, and its class.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClassEntry {
    pub handler: String,
    /// The entry, as the table states it.
    pub entry: String,
    pub core: u32,
    pub level: u32,
    pub class: String,
}

/// What a hardware level's code does that its class forbids.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Breach {
    pub subject: String,
    pub function: String,
    pub site: u32,
    pub breach: String,
}

/// The cached data a context's strict code references.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StrictData {
    pub subject: String,
    pub references: usize,
    pub writable: Vec<String>,
    pub read_only: Vec<String>,
}

/// A context's calls into the panic machinery.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ContextPanics {
    pub context: String,
    pub calls: Vec<Call>,
}

/// A call, by caller and callee.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    pub caller: String,
    pub callee: String,
}

/// What the handlers' code does that interrupt context should not.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HandlerCode {
    /// Floating-point sites, by function and site.
    pub float: Vec<(String, u32)>,
    pub panics: Vec<Call>,
    /// Functions in cached memory.
    pub cached: Vec<String>,
}

/// The strict and the task code of the interrupt contexts.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CodeSummary {
    pub strict_functions: usize,
    pub strict_bytes: u64,
    /// Each context's strict code in cached memory, then the panic path's.
    pub by_level: Vec<LevelCode>,
    pub task_functions: usize,
    pub task_bytes: u64,
    pub task_roots: Vec<String>,
}

/// One context's strict code in cached memory.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LevelCode {
    pub context: String,
    pub functions: usize,
    pub bytes: u64,
}

/// The cached data the handler code references, and the SRAM.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DataSummary {
    pub references: usize,
    pub objects: usize,
    pub object_bytes: u64,
    pub sram_usable: u64,
    pub sram_placed: u64,
}

/// A strict handler function in cached memory and the path to it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CachedPath {
    pub function: String,
    pub krate: String,
    pub address: u32,
    pub size: u32,
    pub context: String,
    /// Each function on the path, by name and address.
    pub path: Vec<(String, u32)>,
}

/// A static reference into cached memory.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalReference {
    pub function: String,
    pub site: u32,
    pub target: u64,
}

/// One hart's interrupt stack bound.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Hart {
    pub core: u32,
    pub bound: Depth,
    pub usable: Measured,
    /// The bound's state: `proven`, `conditional (…)` or `partial`.
    pub state: String,
    pub assumptions: Vec<String>,
    /// The sites where a handler lowers the interrupt level, and how.
    pub drops: Vec<(u32, String)>,
    pub levels: Vec<Level>,
}

/// One level (or the exception) of a hart.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Level {
    pub label: String,
    pub bound: Depth,
    pub frame: u64,
    /// The critical path: each function's frame.
    pub path: Vec<(u64, String)>,
    pub unresolved: Vec<Unresolved>,
}

/// A site the level's bound could not follow.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Unresolved {
    pub reason: String,
    /// Its address; none for a hole of the whole image.
    pub site: Option<u32>,
    pub function: String,
}

/// What the image linker placed: the strict code and data, moved with their
/// whole input sections, and what it could not place.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Linked {
    pub functions: Vec<LinkedFunction>,
    pub objects: Vec<LinkedObject>,
    pub unplaced: Vec<Unplaced>,
}

/// A strict function the image linker placed.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LinkedFunction {
    pub name: String,
    pub file: String,
    pub section: String,
    pub size: u64,
    pub section_bytes: u64,
    pub other_symbols: Vec<String>,
}

/// An input section of strict data the image linker placed.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LinkedObject {
    pub section: String,
    pub file: String,
    pub fill: Fill,
    pub section_bytes: u64,
    pub symbols: Vec<String>,
    pub reached_by: Vec<String>,
}

/// What a placed data section holds.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Fill {
    ReadOnly,
    Initialized,
    Zero,
}

/// An address the strict code reaches that no input section holds.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Unplaced {
    pub address: u64,
    pub reached_by: Vec<String>,
}

impl Linked {
    /// The two lines of totals.
    pub fn summary(&self) -> String {
        let code = self
            .functions
            .iter()
            .fold(0_u64, |sum, function| sum.saturating_add(function.size));
        let data = self.objects.iter().fold(0_u64, |sum, object| {
            sum.saturating_add(object.section_bytes)
        });
        let mut out = format!(
            "strict code placed by the image linker: {} functions, {code} bytes\n",
            self.functions.len()
        );
        push_line!(
            out,
            "strict data placed by the image linker: {} input sections, {data} bytes; \
             {} addresses no input section holds",
            self.objects.len(),
            self.unplaced.len()
        );
        out
    }

    /// The totals, then every placed function, section and address.
    pub fn render(&self) -> String {
        let mut out = self.summary();
        out.push_str("\nStrict code placed by the image linker (whole input sections)\nname\tinput file\tinput section\tsize\tsection bytes before relaxation\tother symbols of the section\n");
        for function in &self.functions {
            push_line!(
                out,
                "{}\t{}\t{}\t{}\t{}\t{}",
                function.name,
                function.file,
                function.section,
                function.size,
                function.section_bytes,
                function.other_symbols.join(", ")
            );
        }
        out.push_str("\nStrict data placed by the image linker (whole input sections)\ninput section\tinput file\tcontents\tsection bytes\tsymbols of the section\treached by\n");
        for object in &self.objects {
            push_line!(
                out,
                "{}\t{}\t{}\t{}\t{}\t{}",
                object.section,
                object.file,
                match object.fill {
                    Fill::ReadOnly => "read-only",
                    Fill::Initialized => "initialized",
                    Fill::Zero => "zero-filled",
                },
                object.section_bytes,
                object.symbols.join(", "),
                object.reached_by.join(", ")
            );
        }
        if !self.unplaced.is_empty() {
            out.push_str("\nAddresses the strict code reaches that no input section holds (left in place)\naddress\treached by\n");
            for unplaced in &self.unplaced {
                push_line!(
                    out,
                    "{:#x}\t{}",
                    unplaced.address,
                    unplaced.reached_by.join(", ")
                );
            }
        }
        out
    }
}

impl CodeSummary {
    fn render(&self, out: &mut String) {
        let levels: Vec<String> = self
            .by_level
            .iter()
            .map(|level| {
                format!(
                    "{}: {} functions, {} bytes",
                    level.context, level.functions, level.bytes
                )
            })
            .collect();
        push_line!(
            out,
            "strict handler code in cached memory: {} functions, {} bytes; by level: {}\nexecutor task code in PSRAM: {} functions, {} bytes; tasks: {}",
            self.strict_functions,
            self.strict_bytes,
            if levels.is_empty() {
                "none".to_owned()
            } else {
                levels.join("; ")
            },
            self.task_functions,
            self.task_bytes,
            if self.task_roots.is_empty() {
                "none".to_owned()
            } else {
                self.task_roots.join(", ")
            }
        );
    }
}

impl DataSummary {
    fn render(&self, out: &mut String) {
        push_line!(
            out,
            "cached handler data: {} references to {} objects, {} bytes\nSRAM: usable {}, placed {}, free {} bytes",
            self.references,
            self.objects,
            self.object_bytes,
            self.sram_usable,
            self.sram_placed,
            self.sram_usable.saturating_sub(self.sram_placed)
        );
    }
}

fn render_paths(out: &mut String, paths: &[CachedPath]) {
    out.push_str(
        "Strict cached handler paths\nfunction\tcrate\taddress\tsize\treached from\tpath\n",
    );
    for path in paths {
        let steps: Vec<String> = path
            .path
            .iter()
            .map(|(name, address)| format!("{name} ({address:#010x})"))
            .collect();
        push_line!(
            out,
            "{}\t{}\t{:#010x}\t{}\t{}\t{}",
            path.function,
            path.krate,
            path.address,
            path.size,
            path.context,
            steps.join(" -> ")
        );
    }
}

impl Classes {
    fn render(&self, out: &mut String) {
        push_line!(
            out,
            "classes: {} entries, {} misplaced, {} hardware-class breaches",
            self.entries.len(),
            self.misplaced.len(),
            self.hardware.len()
        );
        for entry in &self.entries {
            push_line!(
                out,
                "  {} ({}): core {} level {}, {}",
                entry.handler,
                entry.entry,
                entry.core,
                entry.level,
                entry.class
            );
        }
        for problem in &self.misplaced {
            push_line!(out, "  misplaced: {problem}");
        }
        for breach in &self.hardware {
            push_line!(
                out,
                "  {}: {} at {:#010x} {}",
                breach.subject,
                breach.function,
                breach.site,
                breach.breach
            );
        }
        for data in &self.strict_data {
            if data.references == 0 {
                continue;
            }
            push_line!(
                out,
                "strict cached data of {} (reported only): {} references, {} writable objects, {} \
                 read-only objects",
                data.subject,
                data.references,
                data.writable.len(),
                data.read_only.len()
            );
            for (kind, objects) in [("writable", &data.writable), ("read-only", &data.read_only)] {
                if !objects.is_empty() {
                    push_line!(out, "    {kind}: {}", objects.join(", "));
                }
            }
        }
        let panics = self.panics.iter().fold(0_usize, |sum, context| {
            sum.saturating_add(context.calls.len())
        });
        push_line!(
            out,
            "strict code panics (reported only): {panics} calls into the panic machinery"
        );
        for context in &self.panics {
            if context.calls.is_empty() {
                continue;
            }
            push_line!(out, "  {}: {}", context.context, context.calls.len());
            for call in &context.calls {
                push_line!(out, "    {} calls {}", call.caller, call.callee);
            }
        }
    }
}

/// The guards' table: each hart's guard against its exception entry and
/// largest frame.
pub fn render_guards(guards: &[Guard]) -> String {
    let mut out = String::from(
        "Interrupt guards (bytes; E includes the exception entry)\nhart\tguard\tE\tlargest frame\tE + frame\tspare\tfunction\n",
    );
    for guard in guards {
        match guard {
            Guard::Declined { core, loss } => push_line!(out, "{core}\t{loss}"),
            Guard::Unknown { core, error } => push_line!(out, "hart {core}: {error}"),
            Guard::Measured {
                core,
                guard,
                exception,
                largest,
                unknown,
            } => {
                let (exception_bytes, exception_partial) = match exception {
                    Depth::Bound(bytes) => (*bytes, false),
                    Depth::Partial(bytes) => (*bytes, true),
                };
                let (frame, function) = largest
                    .as_ref()
                    .map_or((0, "—"), |(bytes, name)| (*bytes, name.as_str()));
                let total = exception_bytes.saturating_add(frame);
                let partial = exception_partial || !unknown.is_empty();
                let spare = i128::from(*guard).saturating_sub(i128::from(total));
                push_line!(
                    out,
                    "{core}\t{guard}\t{exception_bytes}{}\t{frame}\t{total}{}\t{spare}{}\t{function}",
                    if exception_partial { " + ?" } else { "" },
                    if partial { " + ?" } else { "" },
                    if partial { " (at most)" } else { "" }
                );
                for name in unknown {
                    push_line!(out, "  unknown frame: {name}");
                }
            }
        }
    }
    out
}

impl InterruptStack {
    /// The text report.
    pub fn render(&self) -> String {
        let mut out = format!("analysis_resources: {}\n", self.analysis_resources);
        push_line!(out, "{}", self.traps);
        if self.expression_limited_functions != 0 {
            push_line!(
                out,
                "expression limits: {} functions",
                self.expression_limited_functions
            );
        }
        out.push_str(
            "Interrupt stack allocations (bytes)\nhart\tbound\tmargin\tguard\tallocated\tsize source\n",
        );
        for allocation in &self.allocations {
            match allocation {
                Allocation::Unknown { core, error } => push_line!(out, "hart {core}: {error}"),
                Allocation::Allocated {
                    core,
                    bound,
                    margin,
                    margin_percent,
                    guard,
                    allocated,
                    source,
                } => push_line!(
                    out,
                    "{core}\t{}\t{} ({margin_percent}%)\t{guard}\t{}\t{source}",
                    bound.text(),
                    margin.map_or_else(|| "overflow".to_owned(), |margin| margin.to_string()),
                    allocated.text()
                ),
            }
        }
        out.push_str(&render_guards(&self.guards));
        match &self.level_writers {
            LevelWriters::Checked => push_line!(
                out,
                "levels: checked, every CLIC level and route writer runs in start-up or the table"
            ),
            LevelWriters::NotChecked { problems } => {
                push_line!(out, "levels: not checked");
                for problem in problems {
                    push_line!(out, "  {problem}");
                }
            }
        }
        self.classes.render(&mut out);
        let code = &self.handler_code;
        push_line!(
            out,
            "handler code: {} floating-point sites, {} calls into the panic machinery, {} \
             functions in cached memory",
            code.float.len(),
            code.panics.len(),
            code.cached.len()
        );
        self.code.render(&mut out);
        if let Some(data) = &self.data {
            data.render(&mut out);
        }
        for (function, site) in code.float.iter().take(SHOWN) {
            push_line!(out, "  floating point at {site:#010x} in {function}");
        }
        for call in code.panics.iter().take(SHOWN) {
            push_line!(out, "  {} calls {}", call.caller, call.callee);
        }
        for function in code.cached.iter().take(SHOWN) {
            push_line!(out, "  in cached memory: {function}");
        }
        if !self.cached_paths.is_empty() {
            render_paths(&mut out, &self.cached_paths);
        }
        push_line!(
            out,
            "panic code: {} functions in cached memory",
            self.panic_code_cached.len()
        );
        for function in self.panic_code_cached.iter().take(SHOWN) {
            push_line!(out, "  in cached memory: {function}");
        }
        push_line!(
            out,
            "hardware and terminal data: {} static references into cached memory",
            self.terminal_data.len()
        );
        for reference in self.terminal_data.iter().take(SHOWN) {
            push_line!(
                out,
                "  {} at {:#010x} references {:#010x}",
                reference.function,
                reference.site,
                reference.target
            );
        }
        for hart in &self.harts {
            push_line!(
                out,
                "hart {}: {} of {} usable bytes, {}",
                hart.core,
                hart.bound.text(),
                hart.usable.text(),
                hart.state
            );
            for assumption in &hart.assumptions {
                push_line!(out, "  assumes {assumption}");
            }
            if hart.drops.is_empty() {
                push_line!(
                    out,
                    "  nesting: checked, no handler can lower the interrupt level"
                );
            } else {
                push_line!(
                    out,
                    "  nesting: conditional, a level may nest in itself where a handler lowers \
                     the interrupt level:"
                );
                for (site, drop) in &hart.drops {
                    push_line!(out, "    {drop} at {site:#010x}");
                }
            }
            for level in &hart.levels {
                push_line!(
                    out,
                    "  {}: {} (entry frame {})",
                    level.label,
                    level.bound.text(),
                    level.frame
                );
                for (frame, function) in &level.path {
                    push_line!(out, "    {frame:>6} {function}");
                }
                for unresolved in &level.unresolved {
                    push_line!(
                        out,
                        "    unresolved {} {}",
                        unresolved.reason,
                        crate::stack::located(unresolved.site, &unresolved.function)
                    );
                }
            }
        }
        if let Some(linked) = &self.linked {
            out.push_str(&linked.summary());
        }
        out
    }
}

/// The interrupt code's placement: the cached handler code and data, the
/// SRAM, and what the image linker placed.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InterruptPlacement {
    pub code: CodeSummary,
    /// The cached handler functions, size descending.
    pub functions: Vec<CachedFunction>,
    /// The strict handler code by region, in the regions' order.
    pub by_region: Vec<(Place, usize, u64)>,
    pub cached_paths: Vec<CachedPath>,
    pub references: Vec<DataReference>,
    /// The data objects they reference, by address and size.
    pub objects: Vec<DataObject>,
    pub sram: Sram,
    pub linked: Linked,
}

/// A cached function the handler code reaches.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CachedFunction {
    pub name: String,
    pub address: u32,
    pub size: u32,
    /// The levels that reach it.
    pub levels: Vec<String>,
    pub krate: String,
    pub role: Role,
}

/// Which side of the task-poll boundary a function lies on.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Role {
    Strict,
    Task,
}

/// A static reference of handler code into cached data.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DataReference {
    pub name: String,
    pub function: u32,
    pub site: u32,
    pub target: u64,
    /// The sized data object the target lies in, by address and size.
    pub object: Option<(u64, u64)>,
}

/// A sized data object, with every name at its address and size.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DataObject {
    pub address: u64,
    pub size: u64,
    pub names: Vec<String>,
}

/// The SRAM the contract gives, and what is placed in it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Sram {
    pub origin: u32,
    pub end: u32,
    pub usable: u64,
    /// Where the boundary comes from.
    pub source: String,
    pub ranges: Vec<SramRange>,
    /// The union of the ranges in the usable region.
    pub placed: u64,
}

/// A placement range or an allocated SRAM section.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SramRange {
    pub name: String,
    pub start: u64,
    pub end: u64,
}

impl InterruptPlacement {
    /// The summary of the code, the data and the SRAM.
    pub fn data(&self) -> DataSummary {
        DataSummary {
            references: self.references.len(),
            objects: self.objects.len(),
            object_bytes: self
                .objects
                .iter()
                .fold(0_u64, |sum, object| sum.saturating_add(object.size)),
            sram_usable: self.sram.usable,
            sram_placed: self.sram.placed,
        }
    }

    /// The text report: the complete lists, in a fixed order.
    pub fn render(&self) -> String {
        let mut out = String::new();
        self.code.render(&mut out);
        self.data().render(&mut out);
        out.push_str(
            "\nCached handler functions (size descending)\nname\taddress\tsize\tlevels\tcrate\tclass\n",
        );
        let mut crates: BTreeMap<&str, (usize, u64)> = BTreeMap::new();
        for function in &self.functions {
            push_line!(
                out,
                "{}\t{:#010x}\t{}\t{}\t{}\t{}",
                function.name,
                function.address,
                function.size,
                function.levels.join(", "),
                function.krate,
                match function.role {
                    Role::Strict => "strict",
                    Role::Task => "task",
                }
            );
            let total = crates.entry(&function.krate).or_default();
            total.0 = total.0.saturating_add(1);
            total.1 = total.1.saturating_add(u64::from(function.size));
        }
        out.push_str("\nCached handler code by crate\ncrate\tfunctions\tbytes\n");
        let mut crates: Vec<_> = crates.into_iter().collect();
        crates.sort_by(|(a, x), (b, y)| y.1.cmp(&x.1).then(a.cmp(b)));
        for (krate, (functions, bytes)) in crates {
            push_line!(out, "{krate}\t{functions}\t{bytes}");
        }
        out.push_str("\nStrict handler code by region\nregion\tfunctions\tbytes\n");
        for (place, functions, bytes) in &self.by_region {
            push_line!(out, "{}\t{functions}\t{bytes}", place.name());
        }
        out.push('\n');
        render_paths(&mut out, &self.cached_paths);
        out.push_str("\nCached handler data references\nfunction\tfunction address\tsite\ttarget\tobject address\tobject size\tobject names\n");
        for reference in &self.references {
            out.push_str(&format!(
                "{}\t{:#010x}\t{:#010x}\t{:#010x}\t",
                reference.name, reference.function, reference.site, reference.target
            ));
            match reference.object.and_then(|(address, size)| {
                self.objects
                    .iter()
                    .find(|object| object.address == address && object.size == size)
            }) {
                Some(object) => push_line!(
                    out,
                    "{:#010x}\t{}\t{}",
                    object.address,
                    object.size,
                    object.names.join(" | ")
                ),
                None => out.push_str("?\t?\tno sized data symbol\n"),
            }
        }
        out.push_str("\nCached handler data objects\naddress\tsize\tnames\n");
        for object in &self.objects {
            push_line!(
                out,
                "{:#010x}\t{}\t{}",
                object.address,
                object.size,
                object.names.join(" | ")
            );
        }
        let unknown = self
            .references
            .iter()
            .filter(|reference| reference.object.is_none())
            .count();
        push_line!(
            out,
            "\nData accounting: {unknown} references without a sized data symbol; object bytes cover sized objects only. Code targets are excluded. Aliases of the same address and size count once; interior addresses count the whole object. Only static references from resolved handler code are measured."
        );
        out.push_str("\nSRAM accounting\n");
        push_line!(
            out,
            "usable range: {:#010x}..{:#010x}\nboundary source: {}\nPlaced bytes are the union of placement ranges and allocated SRAM sections, including NOLOAD IRQ stacks and DMA; overlaps count once.\nname\tstart\tend",
            self.sram.origin,
            self.sram.end,
            self.sram.source
        );
        for range in &self.sram.ranges {
            push_line!(
                out,
                "{}\t{:#010x}\t{:#010x}",
                range.name,
                range.start,
                range.end
            );
        }
        out.push('\n');
        out.push_str(&self.linked.render());
        out
    }
}

#[cfg(test)]
mod tests;
