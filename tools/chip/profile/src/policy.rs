//! The stack policy of an image family (`stack.toml`, schema 6): the stacks
//! the gate bounds, each by the function that runs on it, the compiler move
//! reporting limit, the margin above a proven bound and the guards below
//! the stacks.
//!
//! A runtime stack, a task's or an interrupt's, has one rule of size: a
//! proven bound sizes it, `align16(ceil(bound * (100 + margin) / 100))`,
//! the margin the policy's per cent or the image's own; a stack whose bound
//! is not proven has the size its image declares. Its guard is the
//! policy's, placed below it unless the image declines it.
//!
//! A policy that names no stacks sets only the compiler move and
//! function-frame reporting limit: the image is compiled with every image
//! flag (frame records included), and the
//! whole-stack check has nothing to bound. A policy that names stacks names the
//! coverage review and, for every core of the chip (`[core.N.task_stack]` and
//! `[core.N.interrupt_stack]`), either the stack's proven root or
//! `unused = true`, and a bootstrap image's stack where the image has one.
//! The gate proves an unused stack: nothing in the image starts the core,
//! routes an interrupt to it or allocates it a byte.
//!
//! A secondary core may instead be a launch template (`launch = "declared"`
//! on both its stacks): it runs only in an image that declares it
//! (`[package.metadata.open-radio] harts`), which resolves the policy with
//! [`StackPolicy::for_image`]; in every other image it is unused. Until then a
//! template slot reads as unused.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use oer_chips_family_facts::RegionName;
use serde::Deserialize;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// The policy schema this gate reads.
pub const SCHEMA: u32 = 6;

/// A target's stack policy.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StackPolicy {
    pub schema: u32,
    /// The review of every linked function without a compiler frame record,
    /// relative to the policy file that names it.
    #[serde(default)]
    pub coverage_policy: Option<PathBuf>,
    /// The reporting threshold for recorded function frames and implicit copies
    /// or moves (`-Z move-size-limit` with `-W large-assignments`).
    pub max_move_bytes: u64,
    /// The margin above a runtime stack's proven bound, a task's or an
    /// interrupt's, in percent: the stack holds
    /// `ceil(bound * (100 + margin) / 100)` bytes above its guard.
    #[serde(default)]
    pub stack_margin_percent: Option<u32>,
    /// What the first, analysis-only link places for every used task stack:
    /// a placeholder to link and analyse with, no limit. Nothing is gated
    /// against it.
    #[serde(default)]
    pub analysis_task_stack_bytes: Option<u32>,
    /// What the first, analysis-only link places for every used interrupt
    /// stack: a placeholder to link and analyse with, no limit. The chip's
    /// generated layout carries it; nothing is gated against it.
    #[serde(default)]
    pub analysis_irq_stack_bytes: Option<u32>,
    /// Reviewed frames above the move limit, scoped to each ELF of the image.
    #[serde(default)]
    pub frame_exceptions: FrameExceptions,
    /// Demangled function-name patterns watched by the reachability report.
    /// `*` matches any substring; all other characters are literal.
    #[serde(default)]
    pub observed_functions: Vec<String>,
    /// The runtime's stacks of each core, by core number: every core of the
    /// chip when the policy names stacks.
    #[serde(default)]
    pub core: BTreeMap<u32, CoreStacks>,
    /// The bootstrap image's only stack.
    #[serde(default)]
    pub bootstrap_stack: Option<BootstrapStack>,
    /// The guard below each used hart's interrupt stack, by hart: a power of
    /// two of at least 16 bytes, its NAPOT watch (debug trigger 2). An image
    /// that declines the guard places none ([`StackGuard`]).
    #[serde(default)]
    pub irq_stack_guard_bytes: BTreeMap<u32, u32>,
    /// The guard below each used hart's task stack, by hart: a power of two
    /// of at least 16 bytes, its NAPOT watch (debug trigger 0).
    #[serde(default)]
    pub task_stack_guard_bytes: BTreeMap<u32, u32>,
    /// The image's choice of the interrupt stacks' guard; not in the policy
    /// file (`[package.metadata.open-radio] irq-stack-guard`).
    #[serde(skip)]
    pub irq_stack_guard: StackGuard,
    /// The image's choice of the task stacks' guard; not in the policy file
    /// (`[package.metadata.open-radio] task-stack-guard`).
    #[serde(skip)]
    pub task_stack_guard: StackGuard,
}

/// Whether an image places a kind of stack's guards.
#[derive(Clone, Copy, Debug, Default, Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum StackGuard {
    /// The policy's guard below each stack, watched by its trigger.
    #[default]
    Placed,
    /// No guard bytes, no rounding and no arming code: an overflow runs
    /// into what lies below the stack.
    Declined,
}

impl StackGuard {
    /// The value the runtime's build script reads
    /// ([`IRQ_STACK_GUARD_ENV`], [`TASK_STACK_GUARD_ENV`]).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Placed => "placed",
            Self::Declined => "declined",
        }
    }
}

/// The variable that carries an image's choice of the interrupt stacks'
/// [`StackGuard`] to the runtime's build script, which compiles the guard's
/// arming only when it is placed.
pub const IRQ_STACK_GUARD_ENV: &str = "OPEN_RADIO_IRQ_STACK_GUARD";

/// The variable that carries an image's choice of the task stacks'
/// [`StackGuard`] to the runtime's build script.
pub const TASK_STACK_GUARD_ENV: &str = "OPEN_RADIO_TASK_STACK_GUARD";

/// The variable that carries the harts an image runs, one bit a hart, to
/// the runtime's build script: it generates line entries, vector tables and
/// secondary entries for these harts alone.
pub const USED_HARTS_ENV: &str = "OPEN_RADIO_USED_HARTS";

/// A frame exception applies to exactly one implementation in its ELF.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FrameExceptions {
    #[serde(default)]
    pub runtime: Vec<FrameException>,
    #[serde(default)]
    pub bootstrap: Vec<FrameException>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FrameException {
    /// Exact demangled name without hashes, with concrete generic arguments.
    pub function: String,
    /// What in the current implementation occupies the frame.
    pub reason: String,
    /// The initial measured frame; subsequent edits may only lower it.
    pub ceiling_bytes: u64,
}

/// The stacks of a policy that names them.
pub struct Stacks<'a> {
    pub coverage_policy: &'a Path,
    pub bootstrap_stack: Option<&'a BootstrapStack>,
}

/// A physical task stack root, keyed by hart; bootstrap has no runtime hart.
#[derive(Debug)]
pub struct StackRoot<'a> {
    pub hart: Option<u32>,
    pub name: String,
    /// The function that runs on the stack from its top.
    pub root: &'a str,
    pub storage: Storage<'a>,
    /// Bytes the deepest call chain must leave unused: the bootstrap's
    /// reserve; none for a runtime task stack, which its bound sizes.
    pub minimum_free_bytes: u32,
}

impl<'a> StackRoot<'a> {
    pub fn bootstrap(stack: &'a BootstrapStack) -> Self {
        Self {
            hart: None,
            name: "bootstrap stack".into(),
            root: &stack.root,
            storage: stack.storage(),
            minimum_free_bytes: stack.minimum_free_bytes,
        }
    }
}

/// One core's task stack and interrupt stack.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(try_from = "CoreStacksFile")]
pub struct CoreStacks {
    pub task_stack: Slot<TaskStack>,
    pub interrupt_stack: Slot<InterruptStack>,
}

/// A core's stacks as the policy file writes them. A [`Slot`] reads its
/// variants untagged and so cannot say why a stack did not read: the task
/// stack's storage is parsed here, above the slot, where its refusal is kept.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CoreStacksFile {
    task_stack: Slot<TaskStackFile>,
    interrupt_stack: Slot<InterruptStack>,
}

impl TryFrom<CoreStacksFile> for CoreStacks {
    type Error = &'static str;

    fn try_from(file: CoreStacksFile) -> std::result::Result<Self, Self::Error> {
        Ok(Self {
            task_stack: match file.task_stack {
                Slot::Unused(unused) => Slot::Unused(unused),
                Slot::Used(stack) => Slot::Used(stack.try_into()?),
            },
            interrupt_stack: file.interrupt_stack,
        })
    }
}

/// A stack the image uses, proven from its root, or `unused = true`: no byte
/// is allocated and the gate proves that nothing runs on it.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum Slot<T> {
    Unused(Unused),
    Used(T),
}

/// The `unused = true` marker of a [`Slot`].
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Unused {
    #[serde(deserialize_with = "only_true")]
    pub unused: bool,
}

fn only_true<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<bool, D::Error> {
    if bool::deserialize(deserializer)? {
        Ok(true)
    } else {
        Err(serde::de::Error::custom(
            "`unused = false`: name the stack's root instead",
        ))
    }
}

/// A launch template's marker: the core runs only in an image that declares
/// it.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Launch {
    Declared,
}

/// A stack that may be a launch template.
pub trait Launched {
    fn launch(&self) -> Option<Launch>;
    fn clear_launch(&mut self);
}

impl<T: Launched> Slot<T> {
    /// The stack, if the image uses it; a launch template the image did not
    /// declare reads as unused.
    pub fn used(&self) -> Option<&T> {
        match self {
            Self::Used(stack) if stack.launch().is_none() => Some(stack),
            Self::Used(_) | Self::Unused(_) => None,
        }
    }

    /// The launch template, before the image resolved it.
    pub fn template(&self) -> Option<&T> {
        match self {
            Self::Used(stack) if stack.launch().is_some() => Some(stack),
            Self::Used(_) | Self::Unused(_) => None,
        }
    }

    /// What the slot is: 0 unused, 1 a launch template, 2 used.
    fn kind(&self) -> u8 {
        match self {
            Self::Unused(_) => 0,
            Self::Used(stack) if stack.launch().is_some() => 1,
            Self::Used(_) => 2,
        }
    }
}

impl Launched for TaskStack {
    fn launch(&self) -> Option<Launch> {
        self.launch
    }
    fn clear_launch(&mut self) {
        self.launch = None;
    }
}

impl Launched for InterruptStack {
    fn launch(&self) -> Option<Launch> {
        self.launch
    }
    fn clear_launch(&mut self) {
        self.launch = None;
    }
}

/// A runtime task stack and the function that runs on it. Its size is
/// its proven bound with the margin, or what its image declares.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(try_from = "TaskStackFile")]
pub struct TaskStack {
    /// The symbol of the function that runs on the stack from its top: the
    /// root of the call chains the gate bounds.
    pub root: String,
    /// Where the stack's capacity comes from: one of the two forms the
    /// policy file can write, read by [`TaskStack::storage`].
    storage: StackStorage,
    /// A secondary core's launch template: it runs only in an image that
    /// declares it.
    pub launch: Option<Launch>,
}

/// A task stack as the policy file writes it: its storage is
/// `storage_symbol`, or `bottom_symbol` and `top_symbol` together.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskStackFile {
    root: String,
    /// The symbol whose size is the stack's capacity.
    #[serde(default)]
    storage_symbol: Option<String>,
    /// For a stack the linker script places as a range rather than an
    /// object: the symbols of its lowest address and of its top.
    #[serde(default)]
    bottom_symbol: Option<String>,
    #[serde(default)]
    top_symbol: Option<String>,
    #[serde(default)]
    launch: Option<Launch>,
}

impl TryFrom<TaskStackFile> for TaskStack {
    type Error = &'static str;

    fn try_from(file: TaskStackFile) -> std::result::Result<Self, Self::Error> {
        Ok(Self {
            root: file.root,
            storage: StackStorage::of(file.storage_symbol, file.bottom_symbol, file.top_symbol)?,
            launch: file.launch,
        })
    }
}

/// The bootstrap image's stack: the function that runs on it, the headroom
/// its deepest call chain keeps, and the entry it hands over to.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(try_from = "BootstrapStackFile")]
pub struct BootstrapStack {
    /// The symbol of the function that runs on the stack from its top.
    pub root: String,
    storage: StackStorage,
    /// Bytes the deepest call chain must leave unused.
    pub minimum_free_bytes: u32,
    /// The symbol, in the stage-two ELF, of the entry the bootstrap jumps
    /// to. A transfer to it ends the stack's path, once the checks verify
    /// in the ELFs that the jump goes there and that the entry installs its
    /// own stack pointer before any stack access.
    pub handoff: Option<String>,
}

/// The bootstrap stack as the policy file writes it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BootstrapStackFile {
    root: String,
    #[serde(default)]
    storage_symbol: Option<String>,
    #[serde(default)]
    bottom_symbol: Option<String>,
    #[serde(default)]
    top_symbol: Option<String>,
    minimum_free_bytes: u32,
    #[serde(default)]
    handoff: Option<String>,
}

impl TryFrom<BootstrapStackFile> for BootstrapStack {
    type Error = &'static str;

    fn try_from(file: BootstrapStackFile) -> std::result::Result<Self, Self::Error> {
        Ok(Self {
            root: file.root,
            storage: StackStorage::of(file.storage_symbol, file.bottom_symbol, file.top_symbol)?,
            minimum_free_bytes: file.minimum_free_bytes,
            handoff: file.handoff,
        })
    }
}

/// Where a stack's capacity comes from, as its stack holds it.
#[derive(Clone, Debug, Eq, PartialEq)]
enum StackStorage {
    /// A sized symbol: the stack object.
    Symbol(String),
    /// The linker script's bottom and top symbols.
    Range { bottom: String, top: String },
}

impl StackStorage {
    /// The storage a policy file writes: `storage_symbol`, or `bottom_symbol`
    /// and `top_symbol` together.
    fn of(
        symbol: Option<String>,
        bottom: Option<String>,
        top: Option<String>,
    ) -> std::result::Result<Self, &'static str> {
        match (symbol, bottom, top) {
            (Some(symbol), None, None) => Ok(Self::Symbol(symbol)),
            (None, Some(bottom), Some(top)) => Ok(Self::Range { bottom, top }),
            _ => Err(
                "a stack needs either `storage_symbol` or both `bottom_symbol` and `top_symbol`",
            ),
        }
    }

    fn view(&self) -> Storage<'_> {
        match self {
            Self::Symbol(symbol) => Storage::Symbol(symbol),
            Self::Range { bottom, top } => Storage::Range { bottom, top },
        }
    }

    fn named(&self) -> bool {
        match self {
            Self::Symbol(symbol) => !symbol.is_empty(),
            Self::Range { bottom, top } => !bottom.is_empty() && !top.is_empty(),
        }
    }
}

/// Where a stack's capacity comes from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Storage<'a> {
    /// A sized symbol: the stack object.
    Symbol(&'a str),
    /// The linker script's bottom and top symbols.
    Range { bottom: &'a str, top: &'a str },
}

/// A stack proven from `bound`, with `margin_percent` above it:
/// `align16(ceil(bound * (100 + margin) / 100))`, the rule of both kinds of
/// runtime stack.
///
/// # Errors
///
/// The size overflows.
pub fn with_margin(bound: u64, margin_percent: u32) -> Result<u64> {
    bound
        .checked_mul(100 + u64::from(margin_percent))
        .map(|scaled| scaled.div_ceil(100))
        .and_then(|bytes| bytes.checked_next_multiple_of(16))
        .ok_or_else(|| format!("a stack of bound {bound} with {margin_percent}% overflows").into())
}

impl TaskStack {
    pub fn storage(&self) -> Storage<'_> {
        self.storage.view()
    }

    fn validate(&self, name: &str) -> Result<()> {
        if !self.storage.named() {
            return Err(format!(
                "`{name}` needs either `storage_symbol` or both `bottom_symbol` and `top_symbol`"
            )
            .into());
        }
        if self.root.is_empty() {
            return Err(format!("`{name}` names no root function").into());
        }
        Ok(())
    }
}

impl BootstrapStack {
    pub fn storage(&self) -> Storage<'_> {
        self.storage.view()
    }

    fn validate(&self) -> Result<()> {
        let name = "bootstrap_stack";
        if !self.storage.named() {
            return Err(format!(
                "`{name}` needs either `storage_symbol` or both `bottom_symbol` and `top_symbol`"
            )
            .into());
        }
        if self.root.is_empty() {
            return Err(format!("`{name}` names no root function").into());
        }
        if self.minimum_free_bytes == 0 {
            return Err(format!("`{name}` needs positive `minimum_free_bytes`").into());
        }
        if self.handoff.as_deref() == Some("") {
            return Err("`bootstrap_stack` names an empty `handoff` symbol".into());
        }
        Ok(())
    }
}

/// A core's dedicated SRAM interrupt stack, sized at link time from its
/// proven bound and the policy's margin, or from the size the image declares
/// where its bound is not proven; there is no independent free-byte reserve
/// and no size of the policy's own.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct InterruptStack {
    /// A secondary core's launch template, as its task stack's.
    #[serde(default)]
    pub launch: Option<Launch>,
}

/// A policy that reuses a base policy (`extends`, relative to this file)
/// with optional additional frame exceptions. Stack allocations and compiler
/// limits remain those of the base.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Extension {
    schema: u32,
    extends: PathBuf,
    #[serde(default)]
    frame_exceptions: FrameExceptions,
    #[serde(default)]
    observed_functions: Vec<String>,
}

impl StackPolicy {
    /// The policy at `path` in `fs`, with the base it extends.
    pub fn load(fs: &dyn oer_tools_os_durable::FileSystem, path: &Path) -> Result<Self> {
        Self::load_with_inputs(
            fs,
            path,
            &mut oer_tools_os_durable::inputs::Inputs::default(),
        )
    }

    /// Record both this policy and any extended base at their actual reads.
    pub fn load_with_inputs(
        fs: &dyn oer_tools_os_durable::FileSystem,
        path: &Path,
        inputs: &mut oer_tools_os_durable::inputs::Inputs,
    ) -> Result<Self> {
        let source = inputs
            .read_to_string(fs, path)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        let table: toml::Table =
            toml::from_str(&source).map_err(|error| format!("{}: {error}", path.display()))?;
        let policy = if table.contains_key("extends") {
            let extension: Extension =
                toml::from_str(&source).map_err(|error| format!("{}: {error}", path.display()))?;
            let base_path = parent(path).join(&extension.extends);
            let base_source = inputs
                .read_to_string(fs, &base_path)
                .map_err(|error| format!("cannot read {}: {error}", base_path.display()))?;
            if toml::from_str::<toml::Table>(&base_source)
                .is_ok_and(|base| base.contains_key("extends"))
            {
                return Err(format!(
                    "{} extends {}, which itself extends another policy; extend the base directly",
                    path.display(),
                    base_path.display()
                )
                .into());
            }
            let mut base = Self::parse(&base_path, &base_source)?;
            if extension.schema != base.schema {
                return Err(format!(
                    "{} has schema {} but its base has schema {}",
                    path.display(),
                    extension.schema,
                    base.schema
                )
                .into());
            }
            base.frame_exceptions
                .runtime
                .extend(extension.frame_exceptions.runtime);
            base.frame_exceptions
                .bootstrap
                .extend(extension.frame_exceptions.bootstrap);
            base.observed_functions.extend(extension.observed_functions);
            base
        } else {
            Self::parse(path, &source)?
        };
        policy.validate()?;
        Ok(policy)
    }

    fn parse(path: &Path, source: &str) -> Result<Self> {
        let mut policy: Self =
            toml::from_str(source).map_err(|error| format!("{}: {error}", path.display()))?;
        policy.coverage_policy = policy
            .coverage_policy
            .map(|coverage| parent(path).join(coverage));
        Ok(policy)
    }

    pub fn validate(&self) -> Result<()> {
        if self.schema != SCHEMA {
            return Err(format!(
                "unsupported stack policy schema {}; expected {SCHEMA}",
                self.schema
            )
            .into());
        }
        if self.max_move_bytes == 0 {
            return Err("the move limit must be positive".into());
        }
        for (name, bytes) in [
            ("analysis_irq_stack_bytes", self.analysis_irq_stack_bytes),
            ("analysis_task_stack_bytes", self.analysis_task_stack_bytes),
        ] {
            if bytes.is_some_and(|bytes| bytes < 16 || bytes % 16 != 0) {
                return Err(format!("`{name}` must be at least 16 bytes and aligned to 16").into());
            }
        }
        let mut observed = std::collections::BTreeSet::new();
        for pattern in &self.observed_functions {
            if pattern.trim().is_empty() || !observed.insert(pattern) {
                return Err(
                    format!("empty or duplicate observed function pattern: {pattern:?}").into(),
                );
            }
        }
        for exceptions in [
            &self.frame_exceptions.runtime,
            &self.frame_exceptions.bootstrap,
        ] {
            let mut names = std::collections::BTreeSet::new();
            for exception in exceptions {
                if exception.function.trim().is_empty()
                    || exception.reason.trim().is_empty()
                    || exception.ceiling_bytes <= self.max_move_bytes
                {
                    return Err("a frame exception needs an exact function, a reason and a ceiling above the move limit".into());
                }
                if !names.insert(&exception.function) {
                    return Err(format!("duplicate frame exception: {}", exception.function).into());
                }
            }
        }
        for (kind, guards) in [
            ("interrupt", &self.irq_stack_guard_bytes),
            ("task", &self.task_stack_guard_bytes),
        ] {
            for (&hart, &bytes) in guards {
                if bytes < 16 || !bytes.is_power_of_two() {
                    return Err(format!(
                        "hart {hart}'s {kind} guard must be a power of two of at least 16 bytes"
                    )
                    .into());
                }
            }
            if !guards.is_empty() && !guards.keys().eq(self.core.keys()) {
                return Err(format!(
                    "the {kind} guards must name every hart of the policy exactly once"
                )
                .into());
            }
        }
        let named = [
            self.coverage_policy.is_some(),
            !self.core.is_empty(),
            self.bootstrap_stack.is_some(),
        ];
        if !named.iter().any(|named| *named) {
            return Ok(());
        }
        let stacks = self.stacks()?;
        self.validate_cores()?;
        if let Some(bootstrap) = stacks.bootstrap_stack {
            bootstrap.validate()?;
        }
        Ok(())
    }

    /// Every hart has both stacks used, both launch templates or both
    /// explicitly unused; core 0 is never a template.
    fn validate_cores(&self) -> Result<()> {
        for (expected, (&hart, stacks)) in self.core.iter().enumerate() {
            if hart as usize != expected {
                return Err(format!("`core.{expected}` is missing from the stack policy").into());
            }
            if stacks.task_stack.kind() != stacks.interrupt_stack.kind() {
                return Err(format!(
                    "hart {hart} needs both stacks used, both launch templates or both unused"
                )
                .into());
            }
            if hart == 0 && stacks.task_stack.template().is_some() {
                return Err("core 0 runs every image; it is no launch template".into());
            }
            if let Some(task) = stacks
                .task_stack
                .used()
                .or_else(|| stacks.task_stack.template())
            {
                task.validate(&format!("core.{hart}.task_stack"))?;
                if self.analysis_task_stack_bytes.is_none() {
                    return Err(
                        "a policy with task stacks names `analysis_task_stack_bytes`, what the \
                         first link places for each"
                            .into(),
                    );
                }
            }
        }
        Ok(())
    }

    /// This policy for an image that runs the harts `declared`: each launch
    /// template a declared hart names becomes used and every other template
    /// unused. A declared
    /// hart without a stack policy of its own, or without a template, is
    /// refused.
    ///
    /// # Errors
    ///
    /// A declared hart the policy does not name, one whose stacks are no
    /// launch template and not used, or a resolved policy that does not
    /// validate.
    pub fn for_image(&self, declared: &[u32]) -> Result<Self> {
        let mut policy = self.clone();
        for &hart in declared {
            let stacks = policy.core.get(&hart).ok_or_else(|| {
                format!("the image declares hart {hart}, which the stack policy does not name")
            })?;
            if stacks.task_stack.used().is_none() && stacks.task_stack.template().is_none() {
                return Err(format!(
                    "the image declares hart {hart}, whose stacks are unused and no launch template"
                )
                .into());
            }
        }
        for (&hart, stacks) in &mut policy.core {
            if stacks.task_stack.template().is_none() {
                continue;
            }
            if declared.contains(&hart) {
                if let Slot::Used(stack) = &mut stacks.task_stack {
                    stack.clear_launch();
                }
                if let Slot::Used(stack) = &mut stacks.interrupt_stack {
                    stack.clear_launch();
                }
            } else {
                stacks.task_stack = Slot::Unused(Unused { unused: true });
                stacks.interrupt_stack = Slot::Unused(Unused { unused: true });
            }
        }
        policy.validate()?;
        Ok(policy)
    }

    /// The harts whose task stack the image uses, one bit per hart: the
    /// stage-two header's used-hart word.
    pub fn used_harts(&self) -> u32 {
        self.core
            .iter()
            .filter(|(_, stacks)| stacks.task_stack.used().is_some())
            .filter_map(|(&hart, _)| 1_u32.checked_shl(hart))
            .fold(0, |mask, bit| mask | bit)
    }

    /// Match the complete fact geometry and require its boot hart's stacks.
    pub fn check_cores(&self, cores: u8, boot_hart: u32) -> Result<()> {
        if self.core.len() != usize::from(cores) {
            return Err(format!("the stack policy names {} cores but the chip has {cores}: every hart needs both stacks", self.core.len()).into());
        }
        if self.task_stack(boot_hart).is_none() {
            return Err(format!("boot hart {boot_hart} needs both stacks").into());
        }
        Ok(())
    }

    /// The cores whose task stack the image does not use.
    pub fn unused_task_cores(&self) -> Vec<u32> {
        self.core
            .iter()
            .filter(|(_, stacks)| stacks.task_stack.used().is_none())
            .map(|(&core, _)| core)
            .collect()
    }

    /// The cores whose interrupt stack the image does not use.
    pub fn unused_interrupt_cores(&self) -> Vec<u32> {
        self.core
            .iter()
            .filter(|(_, stacks)| stacks.interrupt_stack.used().is_none())
            .map(|(&core, _)| core)
            .collect()
    }

    pub fn task_stack(&self, hart: u32) -> Option<&TaskStack> {
        self.core.get(&hart)?.task_stack.used()
    }

    pub fn task_stack_mut(&mut self, hart: u32) -> Option<&mut TaskStack> {
        match &mut self.core.get_mut(&hart)?.task_stack {
            Slot::Used(stack) => Some(stack),
            Slot::Unused(_) => None,
        }
    }

    pub fn stacks(&self) -> Result<Stacks<'_>> {
        match &self.coverage_policy {
            Some(coverage_policy) if !self.core.is_empty() => Ok(Stacks {
                coverage_policy,
                bootstrap_stack: self.bootstrap_stack.as_ref(),
            }),
            _ => Err("a stack policy needs coverage_policy and every hart's stacks".into()),
        }
    }

    pub fn runtime_task_stacks(&self) -> Vec<StackRoot<'_>> {
        self.core
            .iter()
            .filter_map(|(&hart, stacks)| {
                let stack = stacks.task_stack.used()?;
                Some(StackRoot {
                    hart: Some(hart),
                    name: format!("CPU{hart} task stack"),
                    root: &stack.root,
                    storage: stack.storage(),
                    minimum_free_bytes: 0,
                })
            })
            .collect()
    }

    /// This policy with the stacks' margin the image chose, where it chose
    /// one (`[package.metadata.open-radio] stack-margin-percent`, zero
    /// included); else the policy's own.
    #[must_use]
    pub fn with_image_stack_margin(mut self, percent: Option<u32>) -> Self {
        if percent.is_some() {
            self.stack_margin_percent = percent;
        }
        self
    }

    /// This policy with the image's choices of the interrupt stacks' and the
    /// task stacks' guards (`[package.metadata.open-radio] irq-stack-guard`,
    /// `task-stack-guard`).
    #[must_use]
    pub fn with_image_guards(mut self, irq: StackGuard, task: StackGuard) -> Self {
        self.irq_stack_guard = irq;
        self.task_stack_guard = task;
        self
    }

    /// The guard below hart `hart`'s interrupt stack in this image: the
    /// policy's, or zero where the image declines it.
    ///
    /// # Errors
    ///
    /// The image places the guard and the policy names none for the hart.
    pub fn irq_stack_guard_bytes(&self, hart: u32) -> Result<u32> {
        guard_bytes(
            self.irq_stack_guard,
            &self.irq_stack_guard_bytes,
            hart,
            "interrupt",
        )
    }

    /// The guard below hart `hart`'s task stack in this image: the policy's,
    /// or zero where the image declines it.
    ///
    /// # Errors
    ///
    /// The image places the guard and the policy names none for the hart.
    pub fn task_stack_guard_bytes(&self, hart: u32) -> Result<u32> {
        guard_bytes(
            self.task_stack_guard,
            &self.task_stack_guard_bytes,
            hart,
            "task",
        )
    }

    /// The margin above a runtime stack's proven bound, in percent.
    ///
    /// # Errors
    ///
    /// The policy names none.
    pub fn stack_margin_percent(&self) -> Result<u32> {
        self.stack_margin_percent
            .ok_or_else(|| "the stack policy names no `stack_margin_percent`".into())
    }

    /// What the first, analysis-only link places for a used task stack.
    ///
    /// # Errors
    ///
    /// The policy names none.
    pub fn analysis_task_stack_bytes(&self) -> Result<u32> {
        self.analysis_task_stack_bytes
            .ok_or_else(|| "the stack policy names no `analysis_task_stack_bytes`".into())
    }

    /// Explicit per-hart inputs; absent allocations use that hart's chip default.
    pub fn runtime_environment(&self) -> Vec<(String, String)> {
        // A policy that names no stacks (the move limit alone) carries no
        // stack's choice.
        let mut variables = Vec::new();
        if !self.core.is_empty() {
            variables.push((
                IRQ_STACK_GUARD_ENV.to_owned(),
                self.irq_stack_guard.name().to_owned(),
            ));
        }
        if !self.core.is_empty() {
            variables.push((
                TASK_STACK_GUARD_ENV.to_owned(),
                self.task_stack_guard.name().to_owned(),
            ));
            variables.push((USED_HARTS_ENV.to_owned(), self.used_harts().to_string()));
        }
        for (&hart, stacks) in &self.core {
            for (kind, allocation) in [
                // A used task stack takes the policy's analysis placeholder
                // in the first link and its sized allocation from the image
                // linker in the second; an unused one has no byte.
                (
                    "TASK",
                    match stacks.task_stack.used() {
                        Some(_) => self.analysis_task_stack_bytes,
                        None => Some(0),
                    },
                ),
                // A used interrupt stack takes the layout's analysis
                // placeholder in the first link and its sized allocation
                // from the image linker in the second.
                (
                    "IRQ",
                    stacks.interrupt_stack.used().map_or(Some(0), |_| None),
                ),
            ] {
                if let Some(bytes) = allocation {
                    variables.push((
                        format!("OPEN_RADIO_{kind}_STACK_HART{hart}_BYTES"),
                        bytes.to_string(),
                    ));
                }
            }
        }
        variables
    }

    pub fn runtime_profile(&self, base: &crate::Profile) -> Result<crate::Profile> {
        self.validate()?;
        let contract = base
            .facts
            .interrupts
            .as_ref()
            .ok_or("stack geometry requires interrupt facts")?;
        self.check_cores(base.facts.properties.cores, contract.boot_hart)?;
        let mut profile = base.clone();
        let task_region = profile
            .facts
            .memory
            .as_ref()
            .ok_or("task stacks require a memory map")?
            .task_stacks
            .region();
        let placement = profile
            .facts
            .placement
            .as_mut()
            .ok_or("stacks require placement rules")?;
        let interrupts = profile
            .facts
            .interrupts
            .as_mut()
            .ok_or("stacks require interrupt facts")?;
        // Nothing of a hart the image does not run is placed: every per-hart
        // rule of such a hart leaves, with the code generated for it.
        let unused = self.unused_task_cores();
        let runs = |hart: Option<u32>| hart.is_none_or(|hart| !unused.contains(&hart));
        placement.range.retain(|rule| runs(rule.hart));
        placement.symbol.retain(|rule| runs(rule.hart));
        placement.stack_swap.retain(|family| runs(family.hart));
        interrupts.harts.retain(|hart| !unused.contains(hart));
        // The vector table holds one table a hart up to the highest the image
        // runs, as the runtime's build generates it.
        let tabled = interrupts
            .harts
            .iter()
            .max()
            .map_or(0, |hart| hart.saturating_add(1));
        let table_bytes = u64::from(interrupts.vector_table_hart_slots)
            .checked_mul(4 * u64::from(tabled))
            .ok_or("the vector table's size overflows")?;
        placement
            .symbol
            .iter_mut()
            .find(|rule| rule.name == interrupts.vector_table_symbol)
            .ok_or("the placement names no rule for the vector table")?
            .bytes = table_bytes;
        // The guards are the policy's and the image's choice, not the chip's.
        interrupts.irq_stack_guard_bytes = interrupts
            .harts
            .iter()
            .map(|&hart| Ok((hart, self.irq_stack_guard_bytes(hart)?)))
            .collect::<Result<_>>()?;
        // A used stack is sized at link time: an interrupt stack's range
        // lies in SRAM, a task stack's in the region `[memory] task-stacks`
        // names, with no size fixed; the region limits it.
        for (&hart, stacks) in &self.core {
            for (kind, region, used) in [
                (
                    "irq",
                    RegionName::Sram,
                    stacks.interrupt_stack.used().is_some(),
                ),
                ("task", task_region, stacks.task_stack.used().is_some()),
            ] {
                if !used {
                    continue;
                }
                let names = [
                    format!("__runtime_cpu{hart}_{kind}_stack_bottom"),
                    format!("__runtime_cpu{hart}_{kind}_stack_top"),
                ];
                let rule = placement
                    .range
                    .iter()
                    .find(|rule| rule.range == names)
                    .ok_or_else(|| format!("missing hart {hart}'s {kind} stack placement rule"))?;
                if rule.region != region || rule.bytes.is_some() {
                    return Err(format!(
                        "hart {hart}'s {kind} stack's placement is `{region}` with its size \
                         chosen at link time"
                    )
                    .into());
                }
            }
        }
        Ok(profile)
    }
}

/// The guard of `kind` below hart `hart`'s stack: the policy's `guards`
/// entry, or zero where the image declines it.
fn guard_bytes(
    choice: StackGuard,
    guards: &BTreeMap<u32, u32>,
    hart: u32,
    kind: &str,
) -> Result<u32> {
    match choice {
        StackGuard::Declined => Ok(0),
        StackGuard::Placed => guards.get(&hart).copied().ok_or_else(|| {
            format!("the stack policy names no {kind} guard for hart {hart}").into()
        }),
    }
}

fn parent(path: &Path) -> &Path {
    path.parent().unwrap_or(Path::new("."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_tools_os_durable::Memory;
    use std::collections::BTreeSet;

    /// The directory the tests' policies lie in, in their `Memory`.
    const POLICIES: &str = "/policies";

    #[test]
    fn an_image_appends_observed_functions_and_invalid_selectors_are_rejected() {
        let fs = Memory::new();
        let directory = Path::new(POLICIES);
        fs.put(
            &directory.join("base.toml"),
            b"schema=6\nmax_move_bytes=4096\nobserved_functions=['core::fmt::write']",
        )
        .unwrap();
        let extension = directory.join("image.toml");
        fs.put(
            &extension,
            b"schema=6\nextends='base.toml'\nobserved_functions=['app::*']",
        )
        .unwrap();
        let policy = StackPolicy::load(&fs, &extension).unwrap();
        assert_eq!(policy.observed_functions, ["core::fmt::write", "app::*"]);
        for patterns in ["['']", "['core::fmt::write']"] {
            fs.put(
                &extension,
                format!("schema=6\nextends='base.toml'\nobserved_functions={patterns}").as_bytes(),
            )
            .unwrap();
            assert!(StackPolicy::load(&fs, &extension).is_err());
        }
    }

    #[test]
    fn an_extension_adds_exceptions_without_changing_the_base_contract() {
        let fs = Memory::new();
        let directory = Path::new(POLICIES);
        let base_path = directory.join("base.toml");
        let base_source = include_str!("../../../../chips/esp32s31/facts/stack.toml");
        fs.put(&base_path, base_source.as_bytes()).unwrap();
        let base = StackPolicy::load(&fs, &base_path).unwrap();
        let path = directory.join("stack.toml");
        let extension = "schema = 6\nextends = 'base.toml'\n\
            [[frame_exceptions.runtime]]\nfunction = 'test::frame::<u8>'\n\
            reason = 'the local packet buffer'\nceiling_bytes = 8192\n";
        fs.put(&path, extension.as_bytes()).unwrap();
        let mut policy = StackPolicy::load(&fs, &path).unwrap();
        assert_eq!(policy.frame_exceptions.runtime.len(), 1);
        assert_eq!(policy.frame_exceptions.runtime[0].ceiling_bytes, 8192);
        policy.frame_exceptions = FrameExceptions::default();
        assert_eq!(policy, base);

        for invalid in [
            extension.replace("test::frame::<u8>", " "),
            extension.replace("the local packet buffer", " "),
            extension.replace("8192", "4096"),
            format!(
                "{extension}[[frame_exceptions.runtime]]{}",
                extension
                    .split_once("[[frame_exceptions.runtime]]")
                    .unwrap()
                    .1
            ),
        ] {
            fs.put(&path, invalid.as_bytes()).unwrap();
            assert!(StackPolicy::load(&fs, &path).is_err());
        }
    }

    #[test]
    fn tracked_loads_record_the_chip_and_both_policy_files_at_their_reads() {
        let fs = Memory::new();
        let root = Path::new("/repository");
        for (path, text) in oer_chips_family_facts::tracked::FILES {
            fs.put(&root.join(path), text.as_bytes()).unwrap();
        }
        let platform = root.join("chips/esp32s31/facts");
        let policy = platform.join("policy.toml");
        let base = platform.join("base.toml");
        fs.put(&policy, b"schema = 6\nextends = 'base.toml'\n")
            .unwrap();
        fs.put(
            &base,
            include_bytes!("../../../../chips/esp32s31/facts/stack.toml"),
        )
        .unwrap();
        let mut inputs = oer_tools_os_durable::inputs::Inputs::tracked();
        crate::Profile::load_with_inputs(&fs, root, "esp32s31", &mut inputs).unwrap();
        StackPolicy::load_with_inputs(&fs, &policy, &mut inputs).unwrap();
        let digests = inputs.into_digests();
        let layers = [
            "chips/family/facts/layers/family.toml",
            "chips/esp32s31/facts/chip.toml",
            "chips/esp32s31/facts/rom-rev0.toml",
            "chips/esp32s31/facts/modules/esp32-s31-wroom.toml",
            "chips/esp32s31/facts/boards/esp32-s31-function-coreboard-1.toml",
        ]
        .map(|path| root.join(path));
        assert_eq!(digests.len(), layers.len() + 2);
        for path in layers.into_iter().chain([policy, base]) {
            assert_eq!(
                digests[&path],
                oer_tools_os_durable::sha256_file(&fs, &path).unwrap()
            );
        }
    }

    fn profile() -> crate::Profile {
        crate::Profile::tracked("esp32s31").unwrap()
    }
    #[test]
    fn a_used_task_stack_takes_the_placeholder_and_the_link_sizes_it() {
        let base = profile();
        let policy = policy();
        let adjusted = policy.runtime_profile(&base).unwrap();
        let rule = adjusted
            .facts
            .placement
            .as_ref()
            .unwrap()
            .range
            .iter()
            .find(|rule| {
                rule.range
                    == [
                        "__runtime_cpu0_task_stack_bottom".to_owned(),
                        "__runtime_cpu0_task_stack_top".to_owned(),
                    ]
            })
            .unwrap()
            .clone();
        assert_eq!((rule.region, rule.bytes), (RegionName::Psram, None));
        assert_eq!(adjusted.facts.interrupts.as_ref().unwrap().harts, [0]);
        let environment = policy.runtime_environment();
        for expected in [
            ("OPEN_RADIO_TASK_STACK_HART0_BYTES", "16384"),
            ("OPEN_RADIO_TASK_STACK_HART1_BYTES", "0"),
            ("OPEN_RADIO_IRQ_STACK_HART1_BYTES", "0"),
            (TASK_STACK_GUARD_ENV, "placed"),
        ] {
            assert!(
                environment.contains(&(expected.0.into(), expected.1.into())),
                "{expected:?}"
            );
        }
        assert!(
            !environment
                .iter()
                .any(|(key, _)| key.contains("MINIMUM_FREE")
                    || key == "OPEN_RADIO_IRQ_STACK_HART0_BYTES")
        );
    }
    #[test]
    fn an_image_that_runs_one_hart_places_nothing_of_the_other() {
        let base = profile();
        let placement = |profile: &crate::Profile| profile.facts.placement.clone().unwrap();
        let chip = placement(&base);
        let harts = |rules: &mut dyn Iterator<Item = Option<u32>>| -> BTreeSet<Option<u32>> {
            rules.collect()
        };
        assert_eq!(
            harts(&mut chip.symbol.iter().map(|rule| rule.hart)),
            BTreeSet::from([None, Some(0), Some(1)])
        );
        let image = placement(&policy().runtime_profile(&base).unwrap());
        for found in [
            harts(&mut image.symbol.iter().map(|rule| rule.hart)),
            harts(&mut image.range.iter().map(|rule| rule.hart)),
            harts(&mut image.stack_swap.iter().map(|family| family.hart)),
        ] {
            assert!(!found.contains(&Some(1)), "{found:?}");
            assert!(found.contains(&Some(0)), "{found:?}");
        }
        assert!(
            image
                .symbol
                .iter()
                .any(|rule| rule.name == "_runtime_irq_h0_l{n}")
        );
        assert!(
            !image
                .symbol
                .iter()
                .any(|rule| rule.name.starts_with("_runtime_irq_h1_"))
        );
        assert!(
            policy()
                .runtime_environment()
                .contains(&(USED_HARTS_ENV.into(), "1".into()))
        );
        let table = |placement: &oer_chips_family_facts::Placement| {
            placement
                .symbol
                .iter()
                .find(|rule| rule.name == "_runtime_mtvt")
                .unwrap()
                .bytes
        };
        assert_eq!((table(&chip), table(&image)), (512, 256));
        // The stack analysis's roots: nothing of hart 1.
        use oer_chips_family_facts::generate::{RootKind, Stage, roots};
        let hart = |kind: RootKind| match kind {
            RootKind::VectorEntry { hart, .. }
            | RootKind::Handler { hart, .. }
            | RootKind::SecondaryEntry { hart }
            | RootKind::SecondaryFault { hart } => Some(hart),
            RootKind::StageEntry | RootKind::ExceptionEntry => None,
        };
        let of = |profile: &crate::Profile| -> BTreeSet<Option<u32>> {
            roots(&profile.facts, Stage::Runtime)
                .unwrap()
                .into_iter()
                .map(|root| hart(root.kind))
                .collect()
        };
        assert_eq!(of(&base), BTreeSet::from([None, Some(0), Some(1)]));
        assert_eq!(
            of(&policy().runtime_profile(&base).unwrap()),
            BTreeSet::from([None, Some(0)])
        );
    }

    #[test]
    fn a_stack_is_its_bound_with_the_margin_aligned_up() {
        assert_eq!(with_margin(880, 10).unwrap(), 976);
        assert_eq!(with_margin(880, 0).unwrap(), 880);
        assert_eq!(with_margin(881, 0).unwrap(), 896);
        assert_eq!(with_margin(0, 10).unwrap(), 0);
        assert_eq!(with_margin(1, 10).unwrap(), 16);
        assert!(with_margin(u64::MAX, 10).is_err());
        assert!(with_margin(u64::MAX - 7, 0).is_err());
    }
    #[test]
    fn a_policy_with_task_stacks_names_the_first_link_s_placeholder() {
        let mut policy = policy();
        policy.validate().unwrap();
        policy.analysis_task_stack_bytes = None;
        let error = policy.validate().unwrap_err().to_string();
        assert!(error.contains("analysis_task_stack_bytes"), "{error}");
        policy.analysis_task_stack_bytes = Some(8);
        assert!(policy.validate().is_err());
    }
    #[test]
    fn a_handoff_and_a_reserve_belong_to_the_bootstrap_stack_alone() {
        let bootstrap = |handoff: Option<&str>, free: u32| BootstrapStack {
            root: "bootstrap_main".into(),
            storage: StackStorage::Range {
                bottom: "_stack_end".into(),
                top: "_stack_start".into(),
            },
            minimum_free_bytes: free,
            handoff: handoff.map(str::to_owned),
        };
        let mut policy = policy();
        policy.bootstrap_stack = Some(bootstrap(Some("_runtime_start"), 4096));
        policy.validate().unwrap();
        policy.bootstrap_stack = Some(bootstrap(Some(""), 4096));
        assert!(policy.validate().is_err());
        policy.bootstrap_stack = Some(bootstrap(None, 0));
        assert!(policy.validate().is_err());
        // A runtime task stack names neither: its bound sizes it.
        for field in [
            "handoff = 'x'",
            "minimum_free_bytes = 16",
            "launch_bytes = 16",
        ] {
            let text = CORE_0.replace(
                "storage_symbol = 's'\n",
                &format!("storage_symbol = 's'\n{field}\n"),
            );
            assert!(toml::from_str::<StackPolicy>(&text).is_err(), "{field}");
        }
    }
    #[test]
    fn the_task_guards_are_the_policy_s_and_a_declining_image_gets_none() {
        let placed = policy();
        assert_eq!(placed.task_stack_guard_bytes(0).unwrap(), 1024);
        let declined = policy().with_image_guards(StackGuard::Placed, StackGuard::Declined);
        assert_eq!(declined.task_stack_guard_bytes(0).unwrap(), 0);
        assert_eq!(declined.irq_stack_guard_bytes(0).unwrap(), 4096);
        assert!(
            declined
                .runtime_environment()
                .contains(&(TASK_STACK_GUARD_ENV.into(), "declined".into()))
        );
        let mut unnamed = policy();
        unnamed.task_stack_guard_bytes.clear();
        assert!(unnamed.task_stack_guard_bytes(0).is_err());
        let mut odd = policy();
        odd.task_stack_guard_bytes.insert(0, 1000);
        assert!(odd.validate().is_err());
    }
    fn unused_core() -> CoreStacks {
        CoreStacks {
            task_stack: Slot::Unused(Unused { unused: true }),
            interrupt_stack: Slot::Unused(Unused { unused: true }),
        }
    }
    fn policy() -> StackPolicy {
        StackPolicy {
            schema: SCHEMA,
            coverage_policy: Some("own-memory".into()),
            max_move_bytes: 4096,
            stack_margin_percent: Some(10),
            analysis_task_stack_bytes: Some(0x4000),
            analysis_irq_stack_bytes: Some(0x8000),
            frame_exceptions: FrameExceptions::default(),
            observed_functions: Vec::new(),
            core: BTreeMap::from([
                (1, unused_core()),
                (
                    0,
                    CoreStacks {
                        task_stack: Slot::Used(TaskStack {
                            root: "runtime_main".into(),
                            storage: StackStorage::Symbol("task_stack".into()),
                            launch: None,
                        }),
                        interrupt_stack: Slot::Used(InterruptStack { launch: None }),
                    },
                ),
            ]),
            bootstrap_stack: None,
            irq_stack_guard_bytes: [(0, 4096), (1, 1024)].into_iter().collect(),
            task_stack_guard_bytes: [(0, 1024), (1, 1024)].into_iter().collect(),
            irq_stack_guard: StackGuard::Placed,
            task_stack_guard: StackGuard::Placed,
        }
    }
    #[test]
    fn the_policy_writes_its_guards_and_a_declining_image_gets_none() {
        let base = profile();
        let placed = policy().runtime_profile(&base).unwrap();
        assert_eq!(
            placed
                .facts
                .interrupts
                .as_ref()
                .unwrap()
                .irq_stack_guard_bytes,
            BTreeMap::from([(0, 4096)])
        );
        assert!(
            policy()
                .runtime_environment()
                .contains(&(IRQ_STACK_GUARD_ENV.into(), "placed".into()))
        );
        let declining = policy().with_image_guards(StackGuard::Declined, StackGuard::Placed);
        let declined = declining.runtime_profile(&base).unwrap();
        assert_eq!(
            declined
                .facts
                .interrupts
                .as_ref()
                .unwrap()
                .irq_stack_guard_bytes,
            BTreeMap::from([(0, 0)])
        );
        assert!(
            declining
                .runtime_environment()
                .contains(&(IRQ_STACK_GUARD_ENV.into(), "declined".into()))
        );
    }

    #[test]
    fn guards_are_powers_of_two_for_every_hart_of_the_policy() {
        for guards in [
            BTreeMap::from([(0, 4096)]),
            BTreeMap::from([(0, 4096), (1, 1024), (2, 1024)]),
            BTreeMap::from([(0, 0), (1, 1024)]),
            BTreeMap::from([(0, 4095), (1, 1024)]),
        ] {
            let mut invalid = policy();
            invalid.irq_stack_guard_bytes = guards.clone();
            assert!(invalid.validate().is_err(), "{guards:?}");
        }
    }

    #[test]
    fn an_image_keeps_its_interrupt_stacks_unsized_in_sram() {
        let base = profile();
        let before = base.clone();
        let image = policy().runtime_profile(&base).unwrap();
        let contract = image.facts.interrupts.as_ref().unwrap();
        assert_eq!(contract.harts, [0]);
        // The used hart's guard is the policy's.
        assert_eq!(contract.irq_stack_guard_bytes, BTreeMap::from([(0, 4096)]));
        let bottom = format!("__runtime_cpu{}_irq_stack_bottom", 0);
        let range = image
            .facts
            .placement
            .as_ref()
            .unwrap()
            .range
            .iter()
            .find(|rule| rule.range[0] == bottom)
            .unwrap();
        assert_eq!((range.region, range.bytes), (RegionName::Sram, None));
        assert_eq!(base, before);
        // The first link takes the layout's placeholder: no size of the
        // policy's own.
        assert!(
            !policy()
                .runtime_environment()
                .iter()
                .any(|(key, _)| *key == format!("OPEN_RADIO_IRQ_STACK_HART{}_BYTES", 0))
        );
        assert_eq!(policy().stack_margin_percent().unwrap(), 10);
    }

    #[test]
    fn an_interrupt_stack_placed_with_a_fixed_size_or_not_at_all_is_refused() {
        let mut base = profile();
        let name = format!("__runtime_cpu{}_irq_stack_bottom", 0);
        let rule = base
            .facts
            .placement
            .as_mut()
            .unwrap()
            .range
            .iter_mut()
            .find(|rule| rule.range[0] == name)
            .unwrap();
        rule.bytes = Some(1);
        assert!(policy().runtime_profile(&base).is_err());
        base.facts
            .placement
            .as_mut()
            .unwrap()
            .range
            .retain(|rule| rule.range[0] != name);
        assert!(policy().runtime_profile(&base).is_err());
    }

    #[test]
    fn the_policy_names_no_stack_size_and_needs_its_margin() {
        let mut sizeless = policy();
        sizeless.stack_margin_percent = None;
        assert!(
            sizeless
                .stack_margin_percent()
                .unwrap_err()
                .to_string()
                .contains("stack_margin_percent")
        );
        let mut placeholder = policy();
        placeholder.analysis_irq_stack_bytes = Some(8);
        assert!(placeholder.validate().is_err());
    }

    fn parse(source: &str) -> Result<StackPolicy> {
        let fs = Memory::new();
        let path = Path::new(POLICIES).join("stack.toml");
        fs.put(&path, source.as_bytes()).unwrap();
        StackPolicy::load(&fs, &path)
    }
    const CORE_0: &str = "schema = 6\nmax_move_bytes = 4096\ncoverage_policy = 'c.toml'\n\
        analysis_task_stack_bytes = 0x4000\n\
        [core.0.task_stack]\nroot = 'runtime_main'\nstorage_symbol = 's'\n\
        [core.0.interrupt_stack]\n";
    #[test]
    fn a_stack_names_exactly_one_storage_form() {
        const REFUSAL: &str =
            "a stack needs either `storage_symbol` or both `bottom_symbol` and `top_symbol`";
        for storage in [
            "",
            "bottom_symbol = 'b'\n",
            "storage_symbol = 's'\ntop_symbol = 't'\n",
            "storage_symbol = 's'\nbottom_symbol = 'b'\ntop_symbol = 't'\n",
        ] {
            let stack = format!("root = 'main'\n{storage}");
            let task = format!(
                "schema = 6\nmax_move_bytes = 4096\ncoverage_policy = 'c.toml'\n\
                 analysis_task_stack_bytes = 0x4000\n\
                 [core.0.task_stack]\n{stack}[core.0.interrupt_stack]\n"
            );
            let bootstrap =
                format!("{CORE_0}[bootstrap_stack]\n{stack}minimum_free_bytes = 4096\n");
            for source in [task, bootstrap] {
                let error = parse(&source).unwrap_err().to_string();
                assert!(error.contains(REFUSAL), "{source}: {error}");
            }
        }
        let range = format!(
            "{CORE_0}[bootstrap_stack]\nroot = 'main'\nbottom_symbol = 'b'\n\
             top_symbol = 't'\nminimum_free_bytes = 4096\n"
        );
        let policy = parse(&range).unwrap();
        assert_eq!(
            policy.task_stack(0).unwrap().storage(),
            Storage::Symbol("s")
        );
        assert_eq!(
            policy.bootstrap_stack.as_ref().unwrap().storage(),
            Storage::Range {
                bottom: "b",
                top: "t"
            }
        );
    }
    #[test]
    fn a_policy_names_every_hart_of_synthetic_geometries_used_or_unused() {
        for harts in [1, 3, 7] {
            let mut source = CORE_0.to_string();
            for hart in 1..harts {
                source.push_str(&format!("[core.{hart}.task_stack]\nunused=true\n[core.{hart}.interrupt_stack]\nunused=true\n"));
            }
            let policy = parse(&source).unwrap();
            policy.check_cores(harts, 0).unwrap();
            assert!(policy.check_cores(harts + 1, 0).is_err());
            assert_eq!(
                policy.unused_task_cores(),
                (1..u32::from(harts)).collect::<Vec<_>>()
            );
            assert_eq!(policy.unused_interrupt_cores(), policy.unused_task_cores());
            if harts > 1 {
                assert!(policy.check_cores(harts, u32::from(harts - 1)).is_err());
            }
        }
    }
    #[test]
    fn an_unused_stack_names_nothing_and_a_gap_or_half_a_core_is_refused() {
        let core_1 = |task: &str, interrupt: &str| {
            format!("{CORE_0}[core.1.task_stack]\n{task}\n[core.1.interrupt_stack]\n{interrupt}\n")
        };
        for refused in [
            // unused together with a root, or not unused at all
            core_1("unused = true\nroot = 'start'", "unused = true"),
            core_1("unused = false", "unused = true"),
            core_1("unused = true", "unused = false"),
            // a core that runs a task takes interrupts
            core_1(
                "root = 'core1_main'\nstorage_symbol = 's1'",
                "unused = true",
            ),
            // only core 0 sizes the interrupt stacks
            core_1("unused = true", "allocation_bytes = 4096"),
        ] {
            assert!(parse(&refused).is_err(), "{refused}");
        }
        // core 1 without core 0, core 0 unused, or a core number skipped
        let gap = CORE_0.replace("core.0", "core.1");
        assert!(parse(&gap).is_err());
        let unused_zero = CORE_0.replace(
            "[core.0.task_stack]\nroot = 'runtime_main'\nstorage_symbol = 's'\n",
            "[core.0.task_stack]\nunused = true\n",
        );
        assert!(parse(&unused_zero).is_err());
        let used = core_1("root = 'core1_main'\nstorage_symbol = 's1'", "");
        let policy = parse(&used).unwrap();
        assert!(policy.unused_task_cores().is_empty());
    }
    #[test]
    fn unused_interrupt_stacks_leave_the_contract_and_the_link_environment_names_them() {
        let base = profile();
        let image = policy().runtime_profile(&base).unwrap();
        let contract = image.facts.interrupts.as_ref().unwrap();
        assert_eq!(contract.harts, [0]);
        let placed = |profile: &crate::Profile, hart: u32| {
            profile
                .facts
                .placement
                .as_ref()
                .unwrap()
                .range
                .iter()
                .any(|rule| rule.range[0] == format!("__runtime_cpu{hart}_irq_stack_bottom"))
        };
        assert!(placed(&base, 1) && !placed(&image, 1) && placed(&image, 0));
        assert!(
            policy()
                .runtime_environment()
                .contains(&(format!("OPEN_RADIO_IRQ_STACK_HART{}_BYTES", 1), "0".into()))
        );
        let mut both = policy();
        both.core.remove(&1);
        assert!(both.runtime_profile(&base).is_err());
        let environment = both.runtime_environment();
        assert!(environment.iter().all(|(key, _)| !key.contains("UNUSED")));
    }
}

#[cfg(test)]
mod geometry_tests {
    use super::*;

    #[test]
    fn used_harts_of_synthetic_geometries_take_the_placeholder_and_unused_ones_zero() {
        for harts in [3, 7] {
            let last = harts - 1;
            let mut source = String::from(
                "schema=6\ncoverage_policy='coverage.toml'\nmax_move_bytes=4096\nanalysis_task_stack_bytes=65536\nirq_stack_guard_bytes={",
            );
            source.push_str(
                &(0..harts)
                    .map(|hart| format!("{hart}=1024"))
                    .collect::<Vec<_>>()
                    .join(","),
            );
            source.push_str("}\n");
            for hart in 0..harts {
                if hart == 0 || hart == last {
                    source.push_str(&format!("[core.{hart}.task_stack]\nroot='entry_{hart}'\nstorage_symbol='task_{hart}'\n[core.{hart}.interrupt_stack]\n"));
                } else {
                    source.push_str(&format!("[core.{hart}.task_stack]\nunused=true\n[core.{hart}.interrupt_stack]\nunused=true\n"));
                }
            }
            let policy: StackPolicy = toml::from_str(&source).unwrap();
            policy.validate().unwrap();
            assert_eq!(policy.runtime_task_stacks().len(), 2);
            let environment = policy.runtime_environment();
            let mut base = crate::Profile::tracked("esp32s31").unwrap();
            base.facts.properties.cores = harts as u8;
            let contract = base.facts.interrupts.as_mut().unwrap();
            contract.harts = (0..harts).collect();
            let placement = base.facts.placement.as_mut().unwrap();
            let task_template = placement
                .range
                .iter()
                .find(|rule| rule.range[0].ends_with("task_stack_bottom"))
                .unwrap()
                .clone();
            let irq_template = placement
                .range
                .iter()
                .find(|rule| rule.range[0].ends_with("irq_stack_bottom"))
                .unwrap()
                .clone();
            placement
                .range
                .retain(|rule| !rule.range[0].ends_with("stack_bottom"));
            for hart in 0..harts {
                for (kind, template) in [("task", &task_template), ("irq", &irq_template)] {
                    let mut rule = template.clone();
                    rule.range = [
                        format!("__runtime_cpu{hart}_{kind}_stack_bottom"),
                        format!("__runtime_cpu{hart}_{kind}_stack_top"),
                    ];
                    rule.hart = Some(hart);
                    placement.range.push(rule);
                }
            }
            let adjusted = policy.runtime_profile(&base).unwrap();
            assert_eq!(adjusted.facts.interrupts.as_ref().unwrap().harts, [0, last]);
            let rule = adjusted
                .facts
                .placement
                .as_ref()
                .unwrap()
                .range
                .iter()
                .find(|rule| rule.range[0] == format!("__runtime_cpu{last}_task_stack_bottom"))
                .unwrap();
            assert_eq!(rule.bytes, None);
            for hart in 0..harts {
                assert!(
                    environment.contains(&(
                        format!("OPEN_RADIO_TASK_STACK_HART{hart}_BYTES"),
                        if hart == 0 || hart == last {
                            "65536"
                        } else {
                            "0"
                        }
                        .into()
                    ))
                );
            }
        }
    }
}

#[cfg(test)]
mod launch_tests {
    use super::*;

    const TEMPLATE: &str = "schema = 6\nmax_move_bytes = 4096\ncoverage_policy = 'c.toml'\n\
        analysis_task_stack_bytes = 8192\n\
        irq_stack_guard_bytes = { 0 = 4096, 1 = 1024 }\n\
        [core.0.task_stack]\nroot = 'runtime_main'\nstorage_symbol = 's'\n\
        [core.0.interrupt_stack]\n\
        [core.1.task_stack]\nlaunch = 'declared'\nroot = 'runtime_secondary_main_h1'\n\
        storage_symbol = 's1'\n\
        [core.1.interrupt_stack]\nlaunch = 'declared'\n";

    fn parse(source: &str) -> Result<StackPolicy> {
        let policy: StackPolicy = toml::from_str(source)?;
        policy.validate()?;
        Ok(policy)
    }

    #[test]
    fn an_undeclared_template_is_unused_and_emits_zero_bytes() {
        let raw = parse(TEMPLATE).unwrap();
        // Unresolved, the template reads as unused.
        assert_eq!(raw.unused_task_cores(), [1]);
        let policy = raw.for_image(&[0]).unwrap();
        assert_eq!(policy.unused_task_cores(), [1]);
        assert_eq!(policy.unused_interrupt_cores(), [1]);
        assert_eq!(policy.used_harts(), 0b01);
        let environment = policy.runtime_environment();
        for kind in ["TASK", "IRQ"] {
            assert!(
                environment.contains(&(format!("OPEN_RADIO_{kind}_STACK_HART1_BYTES"), "0".into()))
            );
        }
        assert_eq!(policy.runtime_task_stacks().len(), 1);
    }

    #[test]
    fn a_declared_template_is_used_with_the_placeholder_and_its_root() {
        let policy = parse(TEMPLATE).unwrap().for_image(&[0, 1]).unwrap();
        assert!(policy.unused_task_cores().is_empty());
        assert!(policy.unused_interrupt_cores().is_empty());
        assert_eq!(policy.used_harts(), 0b11);
        let roots = policy.runtime_task_stacks();
        assert_eq!(roots.len(), 2);
        assert_eq!(roots[1].root, "runtime_secondary_main_h1");
        let environment = policy.runtime_environment();
        assert!(environment.contains(&("OPEN_RADIO_TASK_STACK_HART1_BYTES".into(), "8192".into())));
        // The interrupt stack takes the layout's analysis placeholder.
        assert!(
            !environment
                .iter()
                .any(|(key, _)| key == "OPEN_RADIO_IRQ_STACK_HART1_BYTES")
        );
        let profile = policy
            .runtime_profile(&crate::Profile::tracked("esp32s31").unwrap())
            .unwrap();
        assert_eq!(profile.facts.interrupts.as_ref().unwrap().harts, [0, 1]);
    }

    #[test]
    fn a_declared_hart_without_a_template_or_policy_is_refused() {
        let unused = TEMPLATE
            .replace(
                "launch = 'declared'\nroot = 'runtime_secondary_main_h1'\n\
                 storage_symbol = 's1'\n",
                "unused = true\n",
            )
            .replace(
                "[core.1.interrupt_stack]\nlaunch = 'declared'\n",
                "[core.1.interrupt_stack]\nunused = true\n",
            );
        let policy = parse(&unused).unwrap();
        assert!(policy.for_image(&[0, 1]).is_err());
        assert!(policy.for_image(&[0]).is_ok());
        assert!(parse(TEMPLATE).unwrap().for_image(&[0, 2]).is_err());
    }

    #[test]
    fn a_template_needs_both_stacks() {
        for refused in [
            TEMPLATE.replace("[core.1.interrupt_stack]\nlaunch = 'declared'\n", "[core.1.interrupt_stack]\n"),
            TEMPLATE.replace("storage_symbol = 's1'\n", "storage_symbol = 's1'\nlaunch_bytes = 8192\n"),
            TEMPLATE.replace("storage_symbol = 's'\n[core.0.interrupt_stack]\n", "storage_symbol = 's'\nlaunch = 'declared'\n[core.0.interrupt_stack]\nlaunch = 'declared'\n"),
            TEMPLATE.replace("launch = 'declared'\nroot", "launch = 'eager'\nroot"),
        ] {
            assert!(parse(&refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn the_chip_policy_holds_hart_1_as_a_template() {
        let fs = oer_tools_os_durable::Memory::new();
        let path = Path::new("/repository/chips/esp32s31/facts/stack.toml");
        fs.put(
            path,
            include_bytes!("../../../../chips/esp32s31/facts/stack.toml"),
        )
        .unwrap();
        let policy = StackPolicy::load(&fs, path).unwrap();
        assert_eq!(policy.used_harts(), 0b01);
        let template = policy.core[&1].task_stack.template().unwrap();
        assert_eq!(template.root, "runtime_secondary_main_h1");
        let declared = policy.for_image(&[0, 1]).unwrap();
        assert_eq!(declared.used_harts(), 0b11);
        assert!(declared.runtime_environment().contains(&(
            "OPEN_RADIO_TASK_STACK_HART1_BYTES".into(),
            declared.analysis_task_stack_bytes().unwrap().to_string()
        )));
    }
}
