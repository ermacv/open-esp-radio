//! The stack policy of an image family (`stack.toml`, schema 6): the stacks
//! the gate bounds, each by the function that runs on it, the compiler move
//! reporting limit and the runtime headroom the firmware's stack painting
//! enforces.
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
    /// Defaults for every hart, including explicit zero allocations.
    #[serde(default)]
    pub default_task_stack_bytes: BTreeMap<u32, u32>,
    /// The margin above an interrupt stack's proven bound, in percent: the
    /// stack holds `ceil(bound * (100 + margin) / 100)` bytes above its guard.
    #[serde(default)]
    pub irq_stack_margin_percent: Option<u32>,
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
    pub bootstrap_stack: Option<TaskStack>,
    /// The guard below each used hart's interrupt stack, by hart: a power of
    /// two of at least 16 bytes, its NAPOT watch (debug trigger 2). An image
    /// that declines the guard places none ([`IrqStackGuard`]).
    #[serde(default)]
    pub irq_stack_guard_bytes: BTreeMap<u32, u32>,
    /// The image's choice of the interrupt stacks' guard; not in the policy
    /// file (`[package.metadata.open-radio] irq-stack-guard`).
    #[serde(skip)]
    pub irq_stack_guard: IrqStackGuard,
}

/// Whether an image places its interrupt stacks' guards.
#[derive(Clone, Copy, Debug, Default, Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum IrqStackGuard {
    /// The policy's guard below each stack, watched by its trigger.
    #[default]
    Placed,
    /// No guard bytes, no rounding to the next hart's guard and no arming
    /// code: an overflow of hart 0's stack runs below the SRAM's start, one
    /// of hart 1's into the top of hart 0's stack.
    Declined,
}

impl IrqStackGuard {
    /// The value the runtime's build script reads
    /// ([`IRQ_STACK_GUARD_ENV`]).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Placed => "placed",
            Self::Declined => "declined",
        }
    }
}

/// The variable that carries an image's [`IrqStackGuard`] to the runtime's
/// build script, which compiles the guard's arming only when it is placed.
pub const IRQ_STACK_GUARD_ENV: &str = "OPEN_RADIO_IRQ_STACK_GUARD";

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
    pub bootstrap_stack: Option<&'a TaskStack>,
}

/// A physical task stack root, keyed by hart; bootstrap has no runtime hart.
#[derive(Debug)]
pub struct StackRoot<'a> {
    pub hart: Option<u32>,
    pub name: String,
    pub stack: &'a TaskStack,
}

impl<'a> StackRoot<'a> {
    pub fn bootstrap(stack: &'a TaskStack) -> Self {
        Self {
            hart: None,
            name: "bootstrap stack".into(),
            stack,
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

/// One stack, the function that runs on it and the headroom it keeps.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(try_from = "TaskStackFile")]
pub struct TaskStack {
    /// The symbol of the function that runs on the stack from its top: the
    /// root of the call chains the gate bounds.
    pub root: String,
    /// Where the stack's capacity comes from: one of the two forms the
    /// policy file can write, read by [`TaskStack::storage`].
    storage: StackStorage,
    /// Bytes the deepest call chain must leave unused; the runtime's stack
    /// painting holds every exercised workload to the same reserve.
    pub minimum_free_bytes: u32,
    /// This hart's explicit PSRAM allocation; absent uses its chip default.
    pub allocation_bytes: Option<u32>,
    /// The bootstrap stack only: the symbol, in the stage-two ELF, of the
    /// entry the bootstrap jumps to. A transfer to it ends the stack's path,
    /// once the checks verify in the ELFs that the jump goes there and that
    /// the entry installs its own stack pointer before any stack access.
    pub handoff: Option<String>,
    /// A secondary core's launch template: it runs only in an image that
    /// declares it.
    pub launch: Option<Launch>,
    /// A launch template's task allocation in an image that declares the
    /// core: what an image without a proven bound links, and a proven image
    /// links once before it sizes the stack from its bound.
    pub launch_bytes: Option<u32>,
}

/// A stack as the policy file writes it: its storage is `storage_symbol`, or
/// `bottom_symbol` and `top_symbol` together.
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
    minimum_free_bytes: u32,
    #[serde(default)]
    allocation_bytes: Option<u32>,
    #[serde(default)]
    handoff: Option<String>,
    #[serde(default)]
    launch: Option<Launch>,
    #[serde(default)]
    launch_bytes: Option<u32>,
}

impl TryFrom<TaskStackFile> for TaskStack {
    type Error = &'static str;

    fn try_from(file: TaskStackFile) -> std::result::Result<Self, Self::Error> {
        let storage = match (file.storage_symbol, file.bottom_symbol, file.top_symbol) {
            (Some(symbol), None, None) => StackStorage::Symbol(symbol),
            (None, Some(bottom), Some(top)) => StackStorage::Range { bottom, top },
            _ => {
                return Err(
                    "a stack needs either `storage_symbol` or both `bottom_symbol` and `top_symbol`",
                );
            }
        };
        Ok(Self {
            root: file.root,
            storage,
            minimum_free_bytes: file.minimum_free_bytes,
            allocation_bytes: file.allocation_bytes,
            handoff: file.handoff,
            launch: file.launch,
            launch_bytes: file.launch_bytes,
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

/// Where a stack's capacity comes from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Storage<'a> {
    /// A sized symbol: the stack object.
    Symbol(&'a str),
    /// The linker script's bottom and top symbols.
    Range { bottom: &'a str, top: &'a str },
}

impl TaskStack {
    /// The allocation of a stack whose bound is proven: the bound plus the
    /// reserve, rounded up to the 16-byte stack-pointer alignment. The
    /// stack's bottom is the 64-byte aligned start of its section and
    /// carries the watchpoint, so the size has no further constraint.
    pub fn proven_allocation_bytes(&self, bound: u64) -> Result<u32> {
        let bytes = bound
            .checked_add(u64::from(self.minimum_free_bytes))
            .and_then(|bytes| bytes.checked_next_multiple_of(16))
            .ok_or("task stack allocation overflows u64")?;
        u32::try_from(bytes).map_err(|_| {
            format!(
                "task stack bound {bound} + {} free bytes does not fit a u32 allocation",
                self.minimum_free_bytes
            )
            .into()
        })
    }

    pub fn storage(&self) -> Storage<'_> {
        match &self.storage {
            StackStorage::Symbol(symbol) => Storage::Symbol(symbol),
            StackStorage::Range { bottom, top } => Storage::Range { bottom, top },
        }
    }

    fn validate(&self, name: &str) -> Result<()> {
        let named = match &self.storage {
            StackStorage::Symbol(symbol) => !symbol.is_empty(),
            StackStorage::Range { bottom, top } => !bottom.is_empty() && !top.is_empty(),
        };
        if !named {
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
        if [self.allocation_bytes, self.launch_bytes]
            .into_iter()
            .flatten()
            .any(|bytes| bytes % 16 != 0 || bytes <= self.minimum_free_bytes)
        {
            return Err(format!(
                "`{name}` allocation must be aligned to 16 bytes and exceed its reserve"
            )
            .into());
        }
        if self.launch.is_some() && self.launch_bytes.is_none() {
            return Err(format!("`{name}`: a launch template names its `launch_bytes`").into());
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
        if self
            .default_task_stack_bytes
            .values()
            .any(|bytes| bytes % 16 != 0)
        {
            return Err("task defaults must be aligned to 16 bytes".into());
        }
        if self
            .analysis_irq_stack_bytes
            .is_some_and(|bytes| bytes < 16 || bytes % 16 != 0)
        {
            return Err(
                "`analysis_irq_stack_bytes` must be at least 16 bytes and aligned to 16".into(),
            );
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
        for (&hart, &bytes) in &self.irq_stack_guard_bytes {
            if bytes < 16 || !bytes.is_power_of_two() {
                return Err(format!(
                    "hart {hart}'s interrupt guard must be a power of two of at least 16 bytes"
                )
                .into());
            }
        }
        if !self.irq_stack_guard_bytes.is_empty()
            && !self.irq_stack_guard_bytes.keys().eq(self.core.keys())
        {
            return Err(
                "the interrupt guards must name every hart of the policy exactly once".into(),
            );
        }
        if !self.default_task_stack_bytes.is_empty() {
            if self.default_task_stack_bytes.len() != self.core.len() {
                return Err("task defaults must cover every hart".into());
            }
            for (&hart, &bytes) in &self.default_task_stack_bytes {
                let stacks = self
                    .core
                    .get(&hart)
                    .ok_or("default names an unknown hart")?;
                if stacks.task_stack.used().is_some() != (bytes > 0) {
                    return Err("task defaults must preserve used/unused storage".into());
                }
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
            bootstrap.validate("bootstrap_stack")?;
            if bootstrap.handoff.as_deref() == Some("") {
                return Err("`bootstrap_stack` names an empty `handoff` symbol".into());
            }
            if bootstrap.allocation_bytes.is_some() {
                return Err(
                    "bootstrap stack allocation cannot be overridden by a runtime policy".into(),
                );
            }
            if bootstrap.launch.is_some() {
                return Err("the bootstrap stack is no launch template".into());
            }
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
                if task.handoff.is_some() {
                    return Err("`handoff` belongs to the bootstrap stack".into());
                }
            }
        }
        Ok(())
    }

    /// This policy for an image that runs the harts `declared`: each launch
    /// template a declared hart names becomes used, its task default the
    /// template's `launch_bytes`, and every other template unused. A declared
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
            let Some(bytes) = stacks
                .task_stack
                .template()
                .and_then(|task| task.launch_bytes)
            else {
                continue;
            };
            if declared.contains(&hart) {
                if let Slot::Used(stack) = &mut stacks.task_stack {
                    stack.clear_launch();
                }
                if let Slot::Used(stack) = &mut stacks.interrupt_stack {
                    stack.clear_launch();
                }
                if let Some(default) = policy.default_task_stack_bytes.get_mut(&hart) {
                    *default = bytes;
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

    /// A used task stack's allocation: its own, else its hart's default, else
    /// a resolved template's `launch_bytes`.
    fn task_bytes(&self, hart: u32, stack: &TaskStack) -> Option<u32> {
        stack
            .allocation_bytes
            .or_else(|| {
                self.default_task_stack_bytes
                    .get(&hart)
                    .copied()
                    .filter(|bytes| *bytes != 0)
            })
            .or(stack.launch_bytes)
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
                Some(StackRoot {
                    hart: Some(hart),
                    name: format!("CPU{hart} task stack"),
                    stack: stacks.task_stack.used()?,
                })
            })
            .collect()
    }

    /// This policy with the interrupt-stack margin the image chose, where it
    /// chose one (`[package.metadata.open-radio] irq-stack-margin-percent`,
    /// zero included); else the policy's own.
    #[must_use]
    pub fn with_image_irq_stack_margin(mut self, percent: Option<u32>) -> Self {
        if percent.is_some() {
            self.irq_stack_margin_percent = percent;
        }
        self
    }

    /// This policy with the image's choice of the interrupt stacks' guard
    /// (`[package.metadata.open-radio] irq-stack-guard`).
    #[must_use]
    pub fn with_image_irq_stack_guard(mut self, guard: IrqStackGuard) -> Self {
        self.irq_stack_guard = guard;
        self
    }

    /// This policy with the task stacks' reserve the image chose under a
    /// proven bound (`[package.metadata.open-radio] task-stack-reserve-bytes`,
    /// zero included): every runtime task stack's `minimum_free_bytes`. The
    /// caller admits it only for an image that declares its task stacks
    /// proven: under a partial bound the reserve covers the unresolved sites
    /// and stays the policy's.
    #[must_use]
    pub fn with_image_task_stack_reserve(mut self, bytes: Option<u32>) -> Self {
        if let Some(bytes) = bytes {
            for stacks in self.core.values_mut() {
                if let Slot::Used(stack) = &mut stacks.task_stack {
                    stack.minimum_free_bytes = bytes;
                }
            }
        }
        self
    }

    /// The guard below hart `hart`'s interrupt stack in this image: the
    /// policy's, or zero where the image declines it.
    ///
    /// # Errors
    ///
    /// The image places the guard and the policy names none for the hart.
    pub fn irq_stack_guard_bytes(&self, hart: u32) -> Result<u32> {
        match self.irq_stack_guard {
            IrqStackGuard::Declined => Ok(0),
            IrqStackGuard::Placed => {
                self.irq_stack_guard_bytes
                    .get(&hart)
                    .copied()
                    .ok_or_else(|| {
                        format!("the stack policy names no interrupt guard for hart {hart}").into()
                    })
            }
        }
    }

    /// The margin above an interrupt stack's proven bound, in percent.
    ///
    /// # Errors
    ///
    /// The policy names none.
    pub fn irq_stack_margin_percent(&self) -> Result<u32> {
        self.irq_stack_margin_percent
            .ok_or_else(|| "the stack policy names no `irq_stack_margin_percent`".into())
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
        for (&hart, stacks) in &self.core {
            if let Some(task) = stacks.task_stack.used() {
                variables.push((
                    format!("OPEN_RADIO_TASK_STACK_HART{hart}_MINIMUM_FREE_BYTES"),
                    task.minimum_free_bytes.to_string(),
                ));
            }
            for (kind, allocation) in [
                (
                    "TASK",
                    stacks
                        .task_stack
                        .used()
                        .map_or(Some(0), |stack| self.task_bytes(hart, stack)),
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

    pub fn set_task_stack_bytes(profile: &mut crate::Profile, hart: u32, bytes: u32) -> Result<()> {
        let memory = profile
            .facts
            .memory
            .as_ref()
            .ok_or("task stacks require a memory map")?;
        let region = memory.task_stacks.region();
        let within = memory
            .region(region)
            .ok_or_else(|| format!("the task stacks' region `{region}` is not mapped"))?;
        if bytes == 0 || !bytes.is_multiple_of(16) || bytes >= within.length() {
            return Err(
                format!("task stack allocation does not fit aligned `{region}` storage").into(),
            );
        }
        let names = [
            format!("__runtime_cpu{hart}_task_stack_bottom"),
            format!("__runtime_cpu{hart}_task_stack_top"),
        ];
        let rule = profile
            .facts
            .placement
            .as_mut()
            .ok_or("task stacks require exact placement rules")?
            .range
            .iter_mut()
            .find(|rule| rule.range == names)
            .ok_or("missing per-hart task placement rule")?;
        if rule.region != region || rule.bytes.is_none() {
            return Err(format!(
                "a task stack's placement is `[memory] task-stacks`'s `{region}`, of an exact size"
            )
            .into());
        }
        rule.bytes = Some(u64::from(bytes));
        Ok(())
    }

    pub fn proven_task_stacks(&self) -> Result<Vec<StackRoot<'_>>> {
        let stacks = self.runtime_task_stacks();
        if stacks.is_empty() {
            return Err("the image declares its task stacks proven but names none".into());
        }
        if stacks
            .iter()
            .any(|root| root.stack.allocation_bytes.is_some())
        {
            return Err("proven task stacks and allocation_bytes give the size two sources".into());
        }
        Ok(stacks)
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
        for (&hart, stacks) in &self.core {
            if let Some(bytes) = stacks
                .task_stack
                .used()
                .and_then(|stack| self.task_bytes(hart, stack))
            {
                Self::set_task_stack_bytes(&mut profile, hart, bytes)?;
            }
        }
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
        let unused = self.unused_task_cores();
        placement.range.retain(|rule| {
            !unused.iter().any(|hart| {
                ["task", "irq"]
                    .iter()
                    .any(|kind| rule.range[0] == format!("__runtime_cpu{hart}_{kind}_stack_bottom"))
            })
        });
        interrupts.harts.retain(|hart| !unused.contains(hart));
        // The guards are the policy's and the image's choice, not the chip's.
        interrupts.irq_stack_guard_bytes = interrupts
            .harts
            .iter()
            .map(|&hart| Ok((hart, self.irq_stack_guard_bytes(hart)?)))
            .collect::<Result<_>>()?;
        // A used interrupt stack is sized at link time: its range lies in
        // SRAM with no size fixed, and the SRAM region limits it.
        for (&hart, stacks) in &self.core {
            if stacks.interrupt_stack.used().is_none() {
                continue;
            }
            let names = [
                format!("__runtime_cpu{hart}_irq_stack_bottom"),
                format!("__runtime_cpu{hart}_irq_stack_top"),
            ];
            let rule = placement
                .range
                .iter()
                .find(|rule| rule.range == names)
                .ok_or("missing per-hart IRQ placement rule")?;
            if rule.region != RegionName::Sram || rule.bytes.is_some() {
                return Err(
                    "an interrupt stack's placement is SRAM with its size chosen at link time"
                        .into(),
                );
            }
        }
        Ok(profile)
    }
}

fn parent(path: &Path) -> &Path {
    path.parent().unwrap_or(Path::new("."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_tools_os_durable::Memory;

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
            // The chip's stack policy sizes the default task stack.
            "chips/esp32s31/facts/stack.toml",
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
    fn a_task_allocation_binds_the_link_environment_and_exact_psram_range() {
        let base = profile();
        let mut policy = policy();
        policy.task_stack_mut(0).unwrap().allocation_bytes = Some(1 << 20);
        let adjusted = policy.runtime_profile(&base).unwrap();
        let rule = |profile: &crate::Profile| {
            profile
                .facts
                .placement
                .as_ref()
                .unwrap()
                .range
                .iter()
                .find(|rule| {
                    rule.range
                        == [
                            format!("__runtime_cpu{}_task_stack_bottom", 0),
                            format!("__runtime_cpu{}_task_stack_top", 0),
                        ]
                })
                .unwrap()
                .bytes
        };
        assert_eq!(rule(&base), Some(0x30000));
        assert_eq!(rule(&adjusted), Some(1 << 20));
        assert_eq!(adjusted.facts.interrupts.as_ref().unwrap().harts, [0]);
        assert!(policy.runtime_environment().contains(&(
            format!("OPEN_RADIO_TASK_STACK_HART{}_BYTES", 0),
            "1048576".into()
        )));
        for bytes in [0, 4096, 1048577, 1 << 24] {
            policy.task_stack_mut(0).unwrap().allocation_bytes = Some(bytes);
            assert!(policy.runtime_profile(&base).is_err(), "{bytes}");
        }
    }
    #[test]
    fn a_proven_task_stack_is_the_bound_plus_the_reserve_aligned_up() {
        let stack = policy().task_stack(0).unwrap().clone();
        assert_eq!(stack.minimum_free_bytes, 4096);
        assert_eq!(stack.proven_allocation_bytes(880).unwrap(), 4976);
        assert_eq!(stack.proven_allocation_bytes(881).unwrap(), 4992);
        assert_eq!(stack.proven_allocation_bytes(0).unwrap(), 4096);
        assert!(stack.proven_allocation_bytes(u64::MAX).is_err());
        assert!(stack.proven_allocation_bytes(u64::from(u32::MAX)).is_err());
    }
    #[test]
    fn a_bound_whose_alignment_overflows_is_refused() {
        let stack = policy().task_stack(0).unwrap().clone();
        // The bound and the reserve fit a u64; their next multiple of 16
        // does not.
        let bound = u64::MAX - u64::from(stack.minimum_free_bytes) - 7;
        let error = stack
            .proven_allocation_bytes(bound)
            .unwrap_err()
            .to_string();
        assert_eq!(error, "task stack allocation overflows u64");
    }
    #[test]
    fn a_handoff_belongs_to_the_bootstrap_stack_alone() {
        let bootstrap = |handoff: Option<&str>| TaskStack {
            root: "bootstrap_main".into(),
            storage: StackStorage::Range {
                bottom: "_stack_end".into(),
                top: "_stack_start".into(),
            },
            minimum_free_bytes: 4096,
            allocation_bytes: None,
            handoff: handoff.map(str::to_owned),
            launch: None,
            launch_bytes: None,
        };
        let mut policy = policy();
        policy.bootstrap_stack = Some(bootstrap(Some("_runtime_start")));
        policy.validate().unwrap();
        policy.bootstrap_stack = Some(bootstrap(Some("")));
        assert!(policy.validate().is_err());
        policy.bootstrap_stack = Some(bootstrap(None));
        policy.task_stack_mut(0).unwrap().handoff = Some("_runtime_start".into());
        let error = policy.validate().unwrap_err().to_string();
        assert!(error.contains("belongs to the bootstrap stack"), "{error}");
    }
    #[test]
    fn a_proven_task_stack_and_an_explicit_allocation_are_two_sources() {
        let mut policy = policy();
        policy.proven_task_stacks().unwrap();
        policy.task_stack_mut(0).unwrap().allocation_bytes = Some(1 << 20);
        let error = policy.proven_task_stacks().unwrap_err().to_string();
        assert!(error.contains("two sources"), "{error}");
        policy.core.clear();
        assert!(policy.proven_task_stacks().is_err());
    }
    #[test]
    fn the_linked_task_stack_size_replaces_the_exact_range() {
        let mut profile = profile();
        StackPolicy::set_task_stack_bytes(&mut profile, 0, 17264).unwrap();
        let rule = profile
            .facts
            .placement
            .as_ref()
            .unwrap()
            .range
            .iter()
            .find(|rule| {
                rule.range
                    == [
                        format!("__runtime_cpu{}_task_stack_bottom", 0),
                        format!("__runtime_cpu{}_task_stack_top", 0),
                    ]
            })
            .unwrap();
        assert_eq!(rule.bytes, Some(17264));
        assert!(StackPolicy::set_task_stack_bytes(&mut profile, 0, 1 << 24).is_err());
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
            default_task_stack_bytes: BTreeMap::new(),
            irq_stack_margin_percent: Some(10),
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
                            minimum_free_bytes: 4096,
                            allocation_bytes: None,
                            handoff: None,
                            launch: None,
                            launch_bytes: None,
                        }),
                        interrupt_stack: Slot::Used(InterruptStack { launch: None }),
                    },
                ),
            ]),
            bootstrap_stack: None,
            irq_stack_guard_bytes: [(0, 4096), (1, 1024)].into_iter().collect(),
            irq_stack_guard: IrqStackGuard::Placed,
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
        let declining = policy().with_image_irq_stack_guard(IrqStackGuard::Declined);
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
    fn an_image_reserve_replaces_every_task_stacks_minimum_free_bytes() {
        let chosen = policy().with_image_task_stack_reserve(Some(0));
        for root in chosen.runtime_task_stacks() {
            assert_eq!(root.stack.minimum_free_bytes, 0);
        }
        assert_eq!(policy().with_image_task_stack_reserve(None), policy());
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
        assert_eq!((range.region.as_str(), range.bytes), ("sram", None));
        assert_eq!(base, before);
        // The first link takes the layout's placeholder: no size of the
        // policy's own.
        assert!(
            !policy()
                .runtime_environment()
                .iter()
                .any(|(key, _)| *key == format!("OPEN_RADIO_IRQ_STACK_HART{}_BYTES", 0))
        );
        assert_eq!(policy().irq_stack_margin_percent().unwrap(), 10);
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
    fn the_policy_names_no_interrupt_stack_size_and_needs_its_margin() {
        let mut sizeless = policy();
        sizeless.irq_stack_margin_percent = None;
        assert!(
            sizeless
                .irq_stack_margin_percent()
                .unwrap_err()
                .to_string()
                .contains("irq_stack_margin_percent")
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
        [core.0.task_stack]\nroot = 'runtime_main'\nstorage_symbol = 's'\n\
        minimum_free_bytes = 4096\n[core.0.interrupt_stack]\n";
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
            let stack = format!("root = 'main'\n{storage}minimum_free_bytes = 4096\n");
            let task = format!(
                "schema = 6\nmax_move_bytes = 4096\ncoverage_policy = 'c.toml'\n\
                 [core.0.task_stack]\n{stack}[core.0.interrupt_stack]\n"
            );
            let bootstrap = format!("{CORE_0}[bootstrap_stack]\n{stack}");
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
                "root = 'core1_main'\nstorage_symbol = 's1'\nminimum_free_bytes = 4096",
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
            "[core.0.task_stack]\nroot = 'runtime_main'\nstorage_symbol = 's'\n\
        minimum_free_bytes = 4096\n",
            "[core.0.task_stack]\nunused = true\n",
        );
        assert!(parse(&unused_zero).is_err());
        let used = core_1(
            "root = 'core1_main'\nstorage_symbol = 's1'\nminimum_free_bytes = 4096",
            "",
        );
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
mod default_tests {
    use super::*;

    #[test]
    fn per_hart_defaults_seed_proven_stacks_and_unused_slots_still_emit_zero() {
        for harts in [3, 7] {
            let last = harts - 1;
            let mut source = String::from(
                "schema=6\ncoverage_policy='coverage.toml'\nmax_move_bytes=4096\ndefault_task_stack_bytes={",
            );
            source.push_str(
                &(0..harts)
                    .map(|hart| {
                        format!(
                            "{hart}={}",
                            if hart == 0 || hart == last { 65536 } else { 0 }
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(","),
            );
            source.push_str("}\nirq_stack_guard_bytes={");
            source.push_str(
                &(0..harts)
                    .map(|hart| format!("{hart}=1024"))
                    .collect::<Vec<_>>()
                    .join(","),
            );
            source.push_str("}\n");
            for hart in 0..harts {
                if hart == 0 || hart == last {
                    source.push_str(&format!("[core.{hart}.task_stack]\nroot='entry_{hart}'\nstorage_symbol='task_{hart}'\nminimum_free_bytes=16\n[core.{hart}.interrupt_stack]\n"));
                } else {
                    source.push_str(&format!("[core.{hart}.task_stack]\nunused=true\n[core.{hart}.interrupt_stack]\nunused=true\n"));
                }
            }
            let policy: StackPolicy = toml::from_str(&source).unwrap();
            policy.validate().unwrap();
            assert_eq!(policy.proven_task_stacks().unwrap().len(), 2);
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
            assert_eq!(rule.bytes, Some(65536));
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
        default_task_stack_bytes = { 0 = 65536, 1 = 0 }\n\
        irq_stack_guard_bytes = { 0 = 4096, 1 = 1024 }\n\
        [core.0.task_stack]\nroot = 'runtime_main'\nstorage_symbol = 's'\n\
        minimum_free_bytes = 4096\n[core.0.interrupt_stack]\n\
        [core.1.task_stack]\nlaunch = 'declared'\nroot = 'runtime_secondary_main_h1'\n\
        storage_symbol = 's1'\nminimum_free_bytes = 1024\nlaunch_bytes = 8192\n\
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
    fn a_declared_template_is_used_with_its_launch_bytes_and_root() {
        let policy = parse(TEMPLATE).unwrap().for_image(&[0, 1]).unwrap();
        assert!(policy.unused_task_cores().is_empty());
        assert!(policy.unused_interrupt_cores().is_empty());
        assert_eq!(policy.used_harts(), 0b11);
        let roots = policy.runtime_task_stacks();
        assert_eq!(roots.len(), 2);
        assert_eq!(roots[1].stack.root, "runtime_secondary_main_h1");
        let environment = policy.runtime_environment();
        assert!(environment.contains(&("OPEN_RADIO_TASK_STACK_HART1_BYTES".into(), "8192".into())));
        // The interrupt stack takes the layout's analysis placeholder.
        assert!(
            !environment
                .iter()
                .any(|(key, _)| key == "OPEN_RADIO_IRQ_STACK_HART1_BYTES")
        );
        // A proven image sizes it from its bound: the template's bytes are no
        // second source.
        assert_eq!(policy.proven_task_stacks().unwrap().len(), 2);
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
                 storage_symbol = 's1'\nminimum_free_bytes = 1024\nlaunch_bytes = 8192\n",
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
    fn a_template_needs_both_stacks_and_its_launch_bytes() {
        for refused in [
            TEMPLATE.replace("[core.1.interrupt_stack]\nlaunch = 'declared'\n", "[core.1.interrupt_stack]\n"),
            TEMPLATE.replace("launch_bytes = 8192\n", ""),
            TEMPLATE.replace("launch_bytes = 8192\n", "launch_bytes = 8200\n"),
            TEMPLATE.replace("minimum_free_bytes = 4096\n[core.0.interrupt_stack]\n", "minimum_free_bytes = 4096\nlaunch = 'declared'\nlaunch_bytes = 8192\n[core.0.interrupt_stack]\nlaunch = 'declared'\n"),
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
        assert_eq!(
            declared.default_task_stack_bytes[&1],
            template.launch_bytes.unwrap()
        );
    }
}
