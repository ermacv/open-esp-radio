//! The stack policy of an image family (`stack.toml`): the stacks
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
//! whole-stack check has nothing to bound. A policy that names stacks names, for
//! every core of the chip (`[core.N.stack]` and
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

use crate::image_harts::{ImageHart, ImageStack, StackGuard, StackSize};
use crate::image_sections::ImageSections;
use oer_build_chip_facts::stacks::{self, Stack};
use oer_build_chip_facts::{FlashWindow, RegionName};
use oer_build_chip_facts::{RuntimeRegion, StandardSection};
use serde::Deserialize;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// A target's stack policy.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StackPolicy {
    /// The reporting threshold for recorded function frames and implicit copies
    /// or moves (`-Z move-size-limit` with `-W large-assignments`).
    pub max_move_bytes: u64,
    /// The largest copy of a constant size the runtime's machine code may make
    /// in a function a root reaches: a larger one is a state moved, and refuses
    /// the build.
    pub max_copy_bytes: u32,
    /// The most octets a future may hold of its own across a wait, the futures
    /// nested in it not counted: more refuses the build.
    pub max_future_own_bytes: u32,
    /// The margin above a runtime stack's proven bound, a task's or an
    /// interrupt's, in percent: the stack holds
    /// `ceil(bound * (100 + margin) / 100)` bytes above its guard.
    #[serde(default)]
    pub stack_margin_percent: Option<u32>,
    /// What the first, analysis-only link places for every used task stack:
    /// a placeholder to link and analyse with, no limit. Nothing is gated
    /// against it.
    #[serde(default)]
    pub analysis_stack_bytes: Option<u32>,
    /// What the first, analysis-only link places for every used interrupt
    /// stack: a placeholder to link and analyse with, no limit. The chip's
    /// generated layout carries it; nothing is gated against it.
    #[serde(default)]
    pub analysis_isr_stack_bytes: Option<u32>,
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
    /// that declines the guard places none ([`StackGuard`](crate::image_harts::StackGuard)).
    #[serde(default)]
    pub isr_stack_guard_bytes: BTreeMap<u32, u32>,
    /// The guard below each used hart's task stack, by hart: a power of two
    /// of at least 16 bytes, its NAPOT watch (debug trigger 0).
    #[serde(default)]
    pub stack_guard_bytes: BTreeMap<u32, u32>,
    /// What the image says of each hart it runs; not in the policy file
    /// (`[package.metadata.open-radio] harts`).
    #[serde(skip)]
    pub image: BTreeMap<u32, ImageHart>,
    /// What the image says of its sections; not in the policy file
    /// (`[package.metadata.open-radio.sections]`).
    #[serde(skip)]
    pub sections: ImageSections,
    /// Whether the image's start paints its stacks; not in the policy file: an image that the
    /// HIL asks how deep they went does.
    #[serde(skip)]
    pub stack_paint: StackPaint,
    /// What the image's program has of the flash's window; not in the policy file
    /// (`[package.metadata.open-radio] flash-window`).
    #[serde(skip)]
    pub flash_window: FlashWindow,
}

/// The variable that carries the harts whose interrupt stack's guard the image
/// places, one bit a hart, to the runtime's build script, which compiles the
/// arming of these alone.
pub const ISR_STACK_GUARDS_ENV: &str = "OPEN_RADIO_ISR_STACK_GUARDS";

/// The same of the task stacks' guards.
pub const STACK_GUARDS_ENV: &str = "OPEN_RADIO_STACK_GUARDS";

/// Whether an image's start paints its stacks, so that how deep each went can be read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StackPaint {
    /// Every word of every stack, before the first is used.
    Painted,
    /// None: the start writes nothing for it.
    #[default]
    Plain,
}

impl StackPaint {
    /// The value the runtime's build script reads ([`STACK_PAINT_ENV`]).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Painted => "painted",
            Self::Plain => "plain",
        }
    }
}

/// The variable that carries an image's [`StackPaint`] to the runtime's build script.
pub const STACK_PAINT_ENV: &str = "OPEN_RADIO_STACK_PAINT";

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
    pub bootstrap_stack: Option<&'a BootstrapStack>,
}

/// A physical task stack root, keyed by hart; bootstrap has no runtime hart.
#[derive(Debug)]
pub struct StackRoot<'a> {
    pub hart: Option<u32>,
    pub name: String,
    /// The function that runs on the stack from its top.
    pub root: &'a str,
    /// The linker's symbols of its bounds.
    pub bounds: StackBounds,
    /// Bytes the deepest call chain must leave unused: the bootstrap's
    /// reserve; none for a runtime task stack, which its bound sizes.
    pub minimum_free_bytes: u32,
}

impl<'a> StackRoot<'a> {
    /// # Errors
    ///
    /// The family's `[[sections]]` do not read or name no bootstrap stack.
    pub fn bootstrap(stack: &'a BootstrapStack) -> Result<Self> {
        Ok(Self {
            hart: None,
            name: "bootstrap stack".into(),
            root: &stack.root,
            bounds: StackBounds::bootstrap()?,
            minimum_free_bytes: stack.minimum_free_bytes,
        })
    }
}

/// One core's task stack and interrupt stack.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CoreStacks {
    pub stack: Slot<MainStack>,
    pub interrupt_stack: Slot<InterruptStack>,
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

impl Launched for MainStack {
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
/// its proven bound with the margin, or what its image declares; its bounds
/// are its hart's ([`StackBounds::runtime`]).
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MainStack {
    /// The symbol of the function that runs on the stack from its top: the
    /// root of the call chains the gate bounds.
    pub root: String,
    /// A secondary core's launch template: it runs only in an image that
    /// declares it.
    #[serde(default)]
    pub launch: Option<Launch>,
}

/// The bootstrap image's stack: the function that runs on it, the headroom
/// its deepest call chain keeps, and the entry it hands over to. Its bounds
/// are the family's `stack` span ([`StackBounds::bootstrap`]).
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BootstrapStack {
    /// The symbol of the function that runs on the stack from its top.
    pub root: String,
    /// Bytes the deepest call chain must leave unused.
    pub minimum_free_bytes: u32,
    /// The symbol, in the stage-two ELF, of the entry the bootstrap jumps
    /// to. A transfer to it ends the stack's path, once the checks verify
    /// in the ELFs that the jump goes there and that the entry installs its
    /// own stack pointer before any stack access.
    #[serde(default)]
    pub handoff: Option<String>,
}

/// The linker's symbols of a stack's lowest address and of its top.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StackBounds {
    pub bottom: String,
    pub top: String,
}

impl StackBounds {
    /// Hart `hart`'s runtime `stack`, by the names of the family's facts
    /// ([`oer_build_chip_facts::stacks`]).
    pub fn runtime(hart: u32, stack: Stack) -> Self {
        Self {
            bottom: stacks::symbol(hart, stacks::Symbol::Bottom(stack)),
            top: stacks::symbol(hart, stacks::Symbol::Top(stack)),
        }
    }

    /// The bootstrap's stack: the bounds of the family's `stack` span of
    /// the bootstrap ([`oer_build_chip_facts::sections`]).
    ///
    /// # Errors
    ///
    /// The family's `[[sections]]` do not read or bound no bootstrap
    /// `stack`.
    pub fn bootstrap() -> Result<Self> {
        let [bottom, top] = oer_build_chip_facts::sections::family()
            .map_err(|error| error.to_string())?
            .sections
            .into_iter()
            .find(|section| {
                section.image == oer_build_chip_facts::sections::SectionImage::Bootstrap
                    && section.id == "stack"
            })
            .and_then(|section| section.bounds)
            .ok_or("the family's `[[sections]]` bound no bootstrap `stack`")?;
        Ok(Self { bottom, top })
    }
}

impl core::fmt::Display for StackBounds {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "`{}`..`{}`", self.bottom, self.top)
    }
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

impl MainStack {
    fn validate(&self, name: &str) -> Result<()> {
        if self.root.is_empty() {
            return Err(format!("`{name}` names no root function").into());
        }
        Ok(())
    }
}

impl BootstrapStack {
    fn validate(&self) -> Result<()> {
        let name = "bootstrap_stack";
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
    extends: PathBuf,
    #[serde(default)]
    frame_exceptions: FrameExceptions,
    #[serde(default)]
    observed_functions: Vec<String>,
}

impl StackPolicy {
    /// The policy at `path` in `fs`, with the base it extends.
    pub fn load(fs: &dyn oer_host_os_files::FileSystem, path: &Path) -> Result<Self> {
        Self::load_with_inputs(fs, path, &mut oer_host_os_files::inputs::Inputs::default())
    }

    /// Record both this policy and any extended base at their actual reads.
    pub fn load_with_inputs(
        fs: &dyn oer_host_os_files::FileSystem,
        path: &Path,
        inputs: &mut oer_host_os_files::inputs::Inputs,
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
        toml::from_str(source).map_err(|error| format!("{}: {error}", path.display()).into())
    }

    pub fn validate(&self) -> Result<()> {
        if self.max_move_bytes == 0 {
            return Err("the move limit must be positive".into());
        }
        if self.max_copy_bytes == 0 {
            return Err("the copy limit must be positive".into());
        }
        if self.max_future_own_bytes == 0 {
            return Err("the futures' limit must be positive".into());
        }
        for (name, bytes) in [
            ("analysis_isr_stack_bytes", self.analysis_isr_stack_bytes),
            ("analysis_stack_bytes", self.analysis_stack_bytes),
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
            ("interrupt", &self.isr_stack_guard_bytes),
            ("task", &self.stack_guard_bytes),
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
        let named = [!self.core.is_empty(), self.bootstrap_stack.is_some()];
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
            if stacks.stack.kind() != stacks.interrupt_stack.kind() {
                return Err(format!(
                    "hart {hart} needs both stacks used, both launch templates or both unused"
                )
                .into());
            }
            if hart == 0 && stacks.stack.template().is_some() {
                return Err("core 0 runs every image; it is no launch template".into());
            }
            if let Some(task) = stacks.stack.used().or_else(|| stacks.stack.template()) {
                task.validate(&format!("core.{hart}.stack"))?;
                if self.analysis_stack_bytes.is_none() {
                    return Err(
                        "a policy with task stacks names `analysis_stack_bytes`, what the \
                         first link places for each"
                            .into(),
                    );
                }
            }
        }
        Ok(())
    }

    /// This policy for an image that runs the harts `declared`, with what the
    /// image says of the stacks of each: each launch template a declared hart
    /// names becomes used and every other template unused. A declared hart without a stack policy of its own, or without a template, is
    /// refused.
    ///
    /// # Errors
    ///
    /// A declared hart the policy does not name, one whose stacks are no
    /// launch template and not used, or a resolved policy that does not
    /// validate.
    pub fn for_image(&self, declared: &[ImageHart]) -> Result<Self> {
        let mut policy = self.clone();
        policy.image = declared.iter().map(|of| (of.hart, *of)).collect();
        for &hart in policy.image.keys() {
            let stacks = policy.core.get(&hart).ok_or_else(|| {
                format!("the image declares hart {hart}, which the stack policy does not name")
            })?;
            if stacks.stack.used().is_none() && stacks.stack.template().is_none() {
                return Err(format!(
                    "the image declares hart {hart}, whose stacks are unused and no launch template"
                )
                .into());
            }
        }
        for (&hart, stacks) in &mut policy.core {
            if stacks.stack.template().is_none() {
                continue;
            }
            if policy.image.contains_key(&hart) {
                if let Slot::Used(stack) = &mut stacks.stack {
                    stack.clear_launch();
                }
                if let Slot::Used(stack) = &mut stacks.interrupt_stack {
                    stack.clear_launch();
                }
            } else {
                stacks.stack = Slot::Unused(Unused { unused: true });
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
            .filter(|(_, stacks)| stacks.stack.used().is_some())
            .filter_map(|(&hart, _)| 1_u32.checked_shl(hart))
            .fold(0, |mask, bit| mask | bit)
    }

    /// Match the complete fact geometry and require its boot hart's stacks.
    pub fn check_cores(&self, cores: u8, boot_hart: u32) -> Result<()> {
        if self.core.len() != usize::from(cores) {
            return Err(format!("the stack policy names {} cores but the chip has {cores}: every hart needs both stacks", self.core.len()).into());
        }
        if self.stack(boot_hart).is_none() {
            return Err(format!("boot hart {boot_hart} needs both stacks").into());
        }
        Ok(())
    }

    /// The cores whose task stack the image does not use.
    pub fn unused_task_cores(&self) -> Vec<u32> {
        self.core
            .iter()
            .filter(|(_, stacks)| stacks.stack.used().is_none())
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

    pub fn stack(&self, hart: u32) -> Option<&MainStack> {
        self.core.get(&hart)?.stack.used()
    }

    pub fn stack_mut(&mut self, hart: u32) -> Option<&mut MainStack> {
        match &mut self.core.get_mut(&hart)?.stack {
            Slot::Used(stack) => Some(stack),
            Slot::Unused(_) => None,
        }
    }

    pub fn stacks(&self) -> Result<Stacks<'_>> {
        if self.core.is_empty() {
            return Err("a stack policy needs every hart's stacks".into());
        }
        Ok(Stacks {
            bootstrap_stack: self.bootstrap_stack.as_ref(),
        })
    }

    pub fn runtime_stacks(&self) -> Vec<StackRoot<'_>> {
        self.core
            .iter()
            .filter_map(|(&hart, stacks)| {
                let stack = stacks.stack.used()?;
                Some(StackRoot {
                    hart: Some(hart),
                    name: format!("CPU{hart} task stack"),
                    root: &stack.root,
                    bounds: StackBounds::runtime(hart, Stack::Main),
                    minimum_free_bytes: 0,
                })
            })
            .collect()
    }

    /// What the image says of hart `hart`: nothing beyond the policy where it
    /// was resolved for none.
    fn image_hart(&self, hart: u32) -> ImageHart {
        self.image
            .get(&hart)
            .copied()
            .unwrap_or(ImageHart::plain(hart))
    }

    /// What the image says of hart `hart`'s `stack`.
    pub fn image_stack(&self, hart: u32, stack: Stack) -> ImageStack {
        let of = self.image_hart(hart);
        match stack {
            Stack::Main => of.stack,
            Stack::Isr => of.isr_stack,
        }
    }

    /// The octets above its guard that the image declares for each hart's
    /// `stack` whose size is its word.
    pub fn declared(&self, stack: Stack) -> BTreeMap<u32, u32> {
        self.image
            .keys()
            .filter_map(|&hart| Some((hart, self.image_stack(hart, stack).size.declared()?)))
            .collect()
    }

    /// The region hart `hart`'s task stack lies in: the image's word, or `chip`, the chip's.
    pub fn stack_region(&self, hart: u32, chip: RuntimeRegion) -> RuntimeRegion {
        self.image_hart(hart).region.unwrap_or(chip)
    }

    /// This policy with the image's word of where its sections lie.
    #[must_use]
    pub const fn with_image_sections(mut self, sections: ImageSections) -> Self {
        self.sections = sections;
        self
    }

    /// This policy with the image's word of the flash's window.
    #[must_use]
    pub const fn with_image_flash_window(mut self, window: FlashWindow) -> Self {
        self.flash_window = window;
        self
    }

    /// This policy with the image's stacks painted by its start, or not.
    #[must_use]
    pub const fn with_image_paint(mut self, paint: StackPaint) -> Self {
        self.stack_paint = paint;
        self
    }

    /// The guard below hart `hart`'s `stack` in this image: the policy's, or
    /// zero where the image declines it.
    ///
    /// # Errors
    ///
    /// The image places the guard and the policy names none for the hart.
    pub fn guard_bytes(&self, hart: u32, stack: Stack) -> Result<u32> {
        let (guards, kind) = match stack {
            Stack::Main => (&self.stack_guard_bytes, "task"),
            Stack::Isr => (&self.isr_stack_guard_bytes, "interrupt"),
        };
        match self.image_stack(hart, stack).guard {
            StackGuard::Declined => Ok(0),
            StackGuard::Placed => guards.get(&hart).copied().ok_or_else(|| {
                format!("the stack policy names no {kind} guard for hart {hart}").into()
            }),
        }
    }

    /// The margin above the proven bound of hart `hart`'s `stack`, in percent:
    /// the image's, or the policy's.
    ///
    /// # Errors
    ///
    /// Neither names one.
    pub fn margin_percent(&self, hart: u32, stack: Stack) -> Result<u32> {
        let own = match self.image_stack(hart, stack).size {
            StackSize::Proven { margin_percent } => margin_percent,
            StackSize::Declared { .. } => None,
        };
        own.or(self.stack_margin_percent)
            .ok_or_else(|| "the stack policy names no `stack_margin_percent`".into())
    }

    /// The margin of each hart's interrupt stack ([`Self::margin_percent`]).
    ///
    /// # Errors
    ///
    /// A hart has none.
    pub fn isr_margins(&self) -> Result<BTreeMap<u32, u32>> {
        self.core
            .keys()
            .map(|&hart| Ok((hart, self.margin_percent(hart, Stack::Isr)?)))
            .collect()
    }

    /// The harts that use `stack` and place its guard, one bit a hart.
    fn guarded(&self, stack: Stack) -> u32 {
        self.core
            .keys()
            .filter(|&&hart| self.image_stack(hart, stack).guard == StackGuard::Placed)
            .filter_map(|&hart| 1_u32.checked_shl(hart))
            .fold(0, |mask, bit| mask | bit)
            & self.used_harts()
    }

    /// What the first, analysis-only link places for a used task stack.
    ///
    /// # Errors
    ///
    /// The policy names none.
    pub fn analysis_stack_bytes(&self) -> Result<u32> {
        self.analysis_stack_bytes
            .ok_or_else(|| "the stack policy names no `analysis_stack_bytes`".into())
    }

    /// Explicit per-hart inputs; absent allocations use that hart's chip default.
    pub fn runtime_environment(&self) -> Vec<(String, String)> {
        // A policy that names no stacks (the move limit alone) carries no
        // stack's choice.
        let mut variables = Vec::new();
        if !self.core.is_empty() {
            variables.push((
                FlashWindow::ENVIRONMENT.to_owned(),
                self.flash_window.name().to_owned(),
            ));
            variables.push((
                ISR_STACK_GUARDS_ENV.to_owned(),
                self.guarded(Stack::Isr).to_string(),
            ));
            variables.push((
                STACK_GUARDS_ENV.to_owned(),
                self.guarded(Stack::Main).to_string(),
            ));
            variables.push((
                STACK_PAINT_ENV.to_owned(),
                self.stack_paint.name().to_owned(),
            ));
            variables.push((USED_HARTS_ENV.to_owned(), self.used_harts().to_string()));
        }
        for section in StandardSection::ALL {
            if let Some(region) = self.sections.of(section) {
                variables.push((
                    stacks::section_environment(section),
                    region.name().to_owned(),
                ));
            }
        }
        for (&hart, stacks) in &self.core {
            for (stack, allocation) in [
                // A used task stack takes the policy's analysis placeholder
                // in the first link and its sized allocation from the image
                // linker in the second; an unused one has no byte.
                (
                    Stack::Main,
                    match stacks.stack.used() {
                        Some(_) => self.analysis_stack_bytes,
                        None => Some(0),
                    },
                ),
                // A used interrupt stack takes the layout's analysis
                // placeholder in the first link and its sized allocation
                // from the image linker in the second.
                (
                    Stack::Isr,
                    stacks.interrupt_stack.used().map_or(Some(0), |_| None),
                ),
            ] {
                if let Some(bytes) = allocation {
                    variables.push((stacks::size_environment(hart, stack), bytes.to_string()));
                }
            }
            if let Some(region) = self.image_hart(hart).region {
                variables.push((stacks::region_environment(hart), region.name().to_owned()));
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
        let memory = profile
            .facts
            .memory
            .clone()
            .ok_or("task stacks require a memory map")?;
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
        interrupts.isr_stack_guard_bytes = interrupts
            .harts
            .iter()
            .map(|&hart| Ok((hart, self.guard_bytes(hart, Stack::Isr)?)))
            .collect::<Result<_>>()?;
        // A section lies where the image or `[memory] sections` says.
        let regions = memory.sections.with(|section| self.sections.of(section));
        for rule in &mut placement.range {
            if let Some(section) = rule.standard {
                rule.region = regions.of(section).region();
            }
        }
        // The entry lies beside the ordinary code where it copies that from the payload.
        if let Some(entry) = &mut placement.entry {
            let text = entry
                .text_of(regions.text.region(), RuntimeRegion::Psram.region())
                .clone();
            entry.text = text;
        }
        // A used stack is sized at link time: an interrupt stack's range
        // lies in SRAM, a task stack's in the region the image or
        // `[memory] stacks` names, with no size fixed; the region limits it.
        for (&hart, stacks) in &self.core {
            let chosen = self.stack_region(hart, memory.stacks).region();
            if memory.region(chosen).is_none() {
                return Err(format!(
                    "hart {hart}'s task stack in `{chosen}`, which the chip does not map"
                )
                .into());
            }
            for (stack, kind, region, used) in [
                (
                    Stack::Isr,
                    "irq",
                    RegionName::Sram,
                    stacks.interrupt_stack.used().is_some(),
                ),
                (
                    Stack::Main,
                    "task",
                    memory.stacks.region(),
                    stacks.stack.used().is_some(),
                ),
            ] {
                if !used {
                    continue;
                }
                let StackBounds { bottom, top } = StackBounds::runtime(hart, stack);
                let names = [bottom, top];
                let rule = placement
                    .range
                    .iter_mut()
                    .find(|rule| rule.range == names)
                    .ok_or_else(|| format!("missing hart {hart}'s {kind} stack placement rule"))?;
                if rule.region != region || rule.bytes.is_some() {
                    return Err(format!(
                        "hart {hart}'s {kind} stack's placement is `{region}` with its size \
                         chosen at link time"
                    )
                    .into());
                }
                if stack == Stack::Main {
                    rule.region = chosen;
                }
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
    use oer_host_os_files::Memory;
    use std::collections::BTreeSet;

    /// The directory the tests' policies lie in, in their `Memory`.
    const POLICIES: &str = "/policies";

    #[test]
    fn an_image_appends_observed_functions_and_invalid_selectors_are_rejected() {
        let fs = Memory::new();
        let directory = Path::new(POLICIES);
        fs.put(
            &directory.join("base.toml"),
            b"max_move_bytes=4096\nmax_copy_bytes=512\nmax_future_own_bytes=512\nobserved_functions=['core::fmt::write']",
        )
        .unwrap();
        let extension = directory.join("image.toml");
        fs.put(
            &extension,
            b"extends='base.toml'\nobserved_functions=['app::*']",
        )
        .unwrap();
        let policy = StackPolicy::load(&fs, &extension).unwrap();
        assert_eq!(policy.observed_functions, ["core::fmt::write", "app::*"]);
        for patterns in ["['']", "['core::fmt::write']"] {
            fs.put(
                &extension,
                format!("extends='base.toml'\nobserved_functions={patterns}").as_bytes(),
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
        let base_source = include_str!("../../../../soc/espressif/esp32s31/decisions/stack.toml");
        fs.put(&base_path, base_source.as_bytes()).unwrap();
        let base = StackPolicy::load(&fs, &base_path).unwrap();
        let path = directory.join("stack.toml");
        let extension = "extends = 'base.toml'\n\
            [[frame_exceptions.runtime]]\nfunction = 'test::frame::<u8>'\n\
            reason = 'the local packet buffer'\nceiling_bytes = 8192\n";
        fs.put(&path, extension.as_bytes()).unwrap();
        let mut policy = StackPolicy::load(&fs, &path).unwrap();
        // The extension's exception, and with it taken out the base's own,
        // whatever they are.
        let added = policy
            .frame_exceptions
            .runtime
            .pop()
            .expect("the extension's exception");
        assert_eq!(added.ceiling_bytes, 8192);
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
        for (path, text) in oer_build_chip_facts::tracked::FILES {
            fs.put(&root.join(path), text.as_bytes()).unwrap();
        }
        let platform = root.join("soc/espressif/esp32s31/facts");
        let policy = platform.join("policy.toml");
        let base = platform.join("base.toml");
        fs.put(&policy, b"extends = 'base.toml'\n").unwrap();
        fs.put(
            &base,
            include_bytes!("../../../../soc/espressif/esp32s31/decisions/stack.toml"),
        )
        .unwrap();
        let mut inputs = oer_host_os_files::inputs::Inputs::tracked();
        crate::Profile::load_with_inputs(&fs, root, "esp32s31", &mut inputs).unwrap();
        StackPolicy::load_with_inputs(&fs, &policy, &mut inputs).unwrap();
        let digests = inputs.into_digests();
        let layers = [
            "soc/espressif/family/facts/layers/family.toml",
            "soc/espressif/family/decisions/layers/boot.toml",
            "soc/espressif/family/decisions/layers/interrupts.toml",
            "soc/espressif/family/decisions/layers/link.toml",
            "soc/espressif/esp32s31/decisions/layers/boot.toml",
            "soc/espressif/esp32s31/decisions/layers/memory.toml",
            "soc/espressif/esp32s31/facts/chip.toml",
            "soc/espressif/esp32s31/facts/rom-rev0.toml",
            "soc/espressif/esp32s31/facts/parts/esp32-s31nrv16.toml",
            "soc/espressif/esp32s31/facts/modules/esp32-s31-wroom.toml",
            "soc/espressif/esp32s31/facts/boards/esp32-s31-function-coreboard-1.toml",
        ]
        .map(|path| root.join(path));
        assert_eq!(digests.len(), layers.len() + 2);
        for path in layers.into_iter().chain([policy, base]) {
            assert_eq!(
                digests[&path],
                oer_host_os_files::sha256_file(&fs, &path).unwrap()
            );
        }
    }

    fn profile() -> crate::Profile {
        crate::Profile::tracked("esp32s31").unwrap()
    }
    #[test]
    fn a_used_stack_takes_the_placeholder_and_the_link_sizes_it() {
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
                        "__runtime_stack_hart0_bottom".to_owned(),
                        "__runtime_stack_hart0_top".to_owned(),
                    ]
            })
            .unwrap()
            .clone();
        assert_eq!((rule.region, rule.bytes), (RegionName::Psram, None));
        assert_eq!(adjusted.facts.interrupts.as_ref().unwrap().harts, [0]);
        let environment = policy.runtime_environment();
        for expected in [
            ("OPEN_RADIO_STACK_HART0_BYTES", "16384"),
            ("OPEN_RADIO_STACK_HART1_BYTES", "0"),
            ("OPEN_RADIO_ISR_STACK_HART1_BYTES", "0"),
            (STACK_GUARDS_ENV, "1"),
            (ISR_STACK_GUARDS_ENV, "1"),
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
                    || key == "OPEN_RADIO_ISR_STACK_HART0_BYTES")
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
                .any(|rule| rule.name == "_runtime_isr_h0_l{n}")
        );
        assert!(
            !image
                .symbol
                .iter()
                .any(|rule| rule.name.starts_with("_runtime_isr_h1_"))
        );
        assert!(
            policy()
                .runtime_environment()
                .contains(&(USED_HARTS_ENV.into(), "1".into()))
        );
        let table = |placement: &oer_build_chip_facts::Placement| {
            placement
                .symbol
                .iter()
                .find(|rule| rule.name == "_runtime_mtvt")
                .unwrap()
                .bytes
        };
        assert_eq!((table(&chip), table(&image)), (512, 256));
        // The stack analysis's roots: nothing of hart 1.
        use oer_build_chip_facts::roots::{RootKind, Stage, roots};
        let hart = |kind: RootKind| match kind {
            RootKind::VectorEntry { hart, .. }
            | RootKind::Handler { hart, .. }
            | RootKind::SecondaryEntry { hart }
            | RootKind::SecondaryFault { hart } => Some(hart),
            RootKind::StageEntry | RootKind::ExceptionEntry | RootKind::UnservedEntry => None,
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
    fn a_policy_with_stacks_names_the_first_link_s_placeholder() {
        let mut policy = policy();
        policy.validate().unwrap();
        policy.analysis_stack_bytes = None;
        let error = policy.validate().unwrap_err().to_string();
        assert!(error.contains("analysis_stack_bytes"), "{error}");
        policy.analysis_stack_bytes = Some(8);
        assert!(policy.validate().is_err());
    }
    #[test]
    fn a_handoff_and_a_reserve_belong_to_the_bootstrap_stack_alone() {
        let bootstrap = |handoff: Option<&str>, free: u32| BootstrapStack {
            root: "bootstrap_main".into(),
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
                "root = 'runtime_main'\n",
                &format!("root = 'runtime_main'\n{field}\n"),
            );
            assert!(toml::from_str::<StackPolicy>(&text).is_err(), "{field}");
        }
    }
    #[test]
    fn the_task_guards_are_the_policy_s_and_a_declining_image_gets_none() {
        let placed = policy();
        assert_eq!(placed.guard_bytes(0, Stack::Main).unwrap(), 1024);
        let mut hart = ImageHart::plain(0);
        hart.stack.guard = StackGuard::Declined;
        let declined = policy().for_image(&[hart]).unwrap();
        assert_eq!(declined.guard_bytes(0, Stack::Main).unwrap(), 0);
        assert_eq!(declined.guard_bytes(0, Stack::Isr).unwrap(), 4096);
        assert!(
            declined
                .runtime_environment()
                .contains(&(STACK_GUARDS_ENV.into(), "0".into()))
        );
        let mut unnamed = policy();
        unnamed.stack_guard_bytes.clear();
        assert!(unnamed.guard_bytes(0, Stack::Main).is_err());
        let mut odd = policy();
        odd.stack_guard_bytes.insert(0, 1000);
        assert!(odd.validate().is_err());
    }
    fn unused_core() -> CoreStacks {
        CoreStacks {
            stack: Slot::Unused(Unused { unused: true }),
            interrupt_stack: Slot::Unused(Unused { unused: true }),
        }
    }
    fn policy() -> StackPolicy {
        StackPolicy {
            max_move_bytes: 4096,
            max_copy_bytes: 512,
            max_future_own_bytes: 512,
            stack_margin_percent: Some(10),
            analysis_stack_bytes: Some(0x4000),
            analysis_isr_stack_bytes: Some(0x8000),
            frame_exceptions: FrameExceptions::default(),
            observed_functions: Vec::new(),
            core: BTreeMap::from([
                (1, unused_core()),
                (
                    0,
                    CoreStacks {
                        stack: Slot::Used(MainStack {
                            root: "runtime_main".into(),
                            launch: None,
                        }),
                        interrupt_stack: Slot::Used(InterruptStack { launch: None }),
                    },
                ),
            ]),
            bootstrap_stack: None,
            isr_stack_guard_bytes: [(0, 4096), (1, 1024)].into_iter().collect(),
            stack_guard_bytes: [(0, 1024), (1, 1024)].into_iter().collect(),
            image: BTreeMap::new(),
            sections: ImageSections::default(),
            stack_paint: StackPaint::Plain,
            flash_window: FlashWindow::Closed,
        }
    }
    #[test]
    fn an_image_s_paint_reaches_the_runtime_s_build() {
        for (paint, says) in [
            (StackPaint::Painted, "painted"),
            (StackPaint::Plain, "plain"),
        ] {
            let environment = policy().with_image_paint(paint).runtime_environment();
            assert!(environment.contains(&(STACK_PAINT_ENV.into(), says.into())));
        }
    }
    #[test]
    fn an_image_s_window_goes_to_the_runtime_s_build_and_is_closed_unless_it_asks() {
        let says = |policy: StackPolicy| {
            policy
                .runtime_environment()
                .into_iter()
                .filter(|(key, _)| key == FlashWindow::ENVIRONMENT)
                .map(|(_, value)| value)
                .collect::<Vec<_>>()
        };
        assert_eq!(says(policy()), ["closed"]);
        assert_eq!(
            says(policy().with_image_flash_window(FlashWindow::Open)),
            ["open"]
        );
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
                .isr_stack_guard_bytes,
            BTreeMap::from([(0, 4096)])
        );
        assert!(
            policy()
                .runtime_environment()
                .contains(&(ISR_STACK_GUARDS_ENV.into(), "1".into()))
        );
        let mut hart = ImageHart::plain(0);
        hart.isr_stack.guard = StackGuard::Declined;
        let declining = policy().for_image(&[hart]).unwrap();
        let declined = declining.runtime_profile(&base).unwrap();
        assert_eq!(
            declined
                .facts
                .interrupts
                .as_ref()
                .unwrap()
                .isr_stack_guard_bytes,
            BTreeMap::from([(0, 0)])
        );
        assert!(
            declining
                .runtime_environment()
                .contains(&(ISR_STACK_GUARDS_ENV.into(), "0".into()))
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
            invalid.isr_stack_guard_bytes = guards.clone();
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
        assert_eq!(contract.isr_stack_guard_bytes, BTreeMap::from([(0, 4096)]));
        let bottom = format!("__runtime_isr_stack_hart{}_bottom", 0);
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
                .any(|(key, _)| *key == format!("OPEN_RADIO_ISR_STACK_HART{}_BYTES", 0))
        );
        assert_eq!(policy().margin_percent(0, Stack::Isr).unwrap(), 10);
    }

    #[test]
    fn an_interrupt_stack_placed_with_a_fixed_size_or_not_at_all_is_refused() {
        let mut base = profile();
        let name = format!("__runtime_isr_stack_hart{}_bottom", 0);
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
                .margin_percent(0, Stack::Main)
                .unwrap_err()
                .to_string()
                .contains("stack_margin_percent")
        );
        let mut placeholder = policy();
        placeholder.analysis_isr_stack_bytes = Some(8);
        assert!(placeholder.validate().is_err());
    }

    fn parse(source: &str) -> Result<StackPolicy> {
        let fs = Memory::new();
        let path = Path::new(POLICIES).join("stack.toml");
        fs.put(&path, source.as_bytes()).unwrap();
        StackPolicy::load(&fs, &path)
    }
    const CORE_0: &str = "max_move_bytes = 4096\nmax_copy_bytes = 512\nmax_future_own_bytes = 512\n\
        analysis_stack_bytes = 0x4000\n\
        [core.0.stack]\nroot = 'runtime_main'\n\
        [core.0.interrupt_stack]\n";
    #[test]
    fn a_stack_s_bounds_are_the_facts_names_never_the_policy_s() {
        // The policy writes no bound: every form it once could is refused.
        for storage in [
            "storage_symbol = 's'\n",
            "bottom_symbol = 'b'\n",
            "bottom_symbol = 'b'\ntop_symbol = 't'\n",
        ] {
            let task = format!(
                "max_move_bytes = 4096\nmax_copy_bytes = 512\nmax_future_own_bytes = 512\n\
                 analysis_stack_bytes = 0x4000\n\
                 [core.0.stack]\nroot = 'main'\n{storage}[core.0.interrupt_stack]\n"
            );
            let bootstrap = format!(
                "{CORE_0}[bootstrap_stack]\nroot = 'main'\n{storage}minimum_free_bytes = 4096\n"
            );
            // A task stack reads in an untagged slot, which names no field.
            assert!(parse(&task).is_err(), "{task}");
            let error = parse(&bootstrap).unwrap_err().to_string();
            assert!(error.contains("unknown field"), "{bootstrap}: {error}");
        }
        // A runtime task stack's bounds are its hart's, by the facts' names;
        // the bootstrap's are the family's `stack` span.
        let policy = parse(&format!(
            "{CORE_0}[bootstrap_stack]\nroot = 'main'\nminimum_free_bytes = 4096\n"
        ))
        .unwrap();
        let [task] = <[StackRoot<'_>; 1]>::try_from(policy.runtime_stacks()).unwrap();
        assert_eq!(task.hart, Some(0));
        assert_eq!(task.bounds, StackBounds::runtime(0, Stack::Main));
        assert_ne!(task.bounds, StackBounds::runtime(0, Stack::Isr));
        let bootstrap = StackRoot::bootstrap(policy.bootstrap_stack.as_ref().unwrap()).unwrap();
        let span = oer_build_chip_facts::sections::family()
            .unwrap()
            .sections
            .into_iter()
            .find(|section| {
                section.image == oer_build_chip_facts::sections::SectionImage::Bootstrap
                    && section.id == "stack"
            })
            .unwrap();
        assert_eq!(
            Some([bootstrap.bounds.bottom, bootstrap.bounds.top]),
            span.bounds
        );
    }
    #[test]
    fn a_policy_names_every_hart_of_synthetic_geometries_used_or_unused() {
        for harts in [1, 3, 7] {
            let mut source = CORE_0.to_string();
            for hart in 1..harts {
                source.push_str(&format!(
                    "[core.{hart}.stack]\nunused=true\n[core.{hart}.interrupt_stack]\nunused=true\n"
                ));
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
            format!("{CORE_0}[core.1.stack]\n{task}\n[core.1.interrupt_stack]\n{interrupt}\n")
        };
        for refused in [
            // unused together with a root, or not unused at all
            core_1("unused = true\nroot = 'start'", "unused = true"),
            core_1("unused = false", "unused = true"),
            core_1("unused = true", "unused = false"),
            // a core that runs a task takes interrupts
            core_1("root = 'core1_main'", "unused = true"),
            // only core 0 sizes the interrupt stacks
            core_1("unused = true", "allocation_bytes = 4096"),
        ] {
            assert!(parse(&refused).is_err(), "{refused}");
        }
        // core 1 without core 0, core 0 unused, or a core number skipped
        let gap = CORE_0.replace("core.0", "core.1");
        assert!(parse(&gap).is_err());
        let unused_zero = CORE_0.replace(
            "[core.0.stack]\nroot = 'runtime_main'\n",
            "[core.0.stack]\nunused = true\n",
        );
        assert!(parse(&unused_zero).is_err());
        let used = core_1("root = 'core1_main'", "");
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
                .any(|rule| rule.range[0] == format!("__runtime_isr_stack_hart{hart}_bottom"))
        };
        assert!(placed(&base, 1) && !placed(&image, 1) && placed(&image, 0));
        assert!(
            policy()
                .runtime_environment()
                .contains(&(format!("OPEN_RADIO_ISR_STACK_HART{}_BYTES", 1), "0".into()))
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
                "max_move_bytes=4096\nmax_copy_bytes=512\nmax_future_own_bytes=512\nanalysis_stack_bytes=65536\nisr_stack_guard_bytes={",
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
                    source.push_str(&format!(
                        "[core.{hart}.stack]\nroot='entry_{hart}'\n[core.{hart}.interrupt_stack]\n"
                    ));
                } else {
                    source.push_str(&format!("[core.{hart}.stack]\nunused=true\n[core.{hart}.interrupt_stack]\nunused=true\n"));
                }
            }
            let policy: StackPolicy = toml::from_str(&source).unwrap();
            policy.validate().unwrap();
            assert_eq!(policy.runtime_stacks().len(), 2);
            let environment = policy.runtime_environment();
            let mut base = crate::Profile::tracked("esp32s31").unwrap();
            base.facts.properties.cores = harts as u8;
            let contract = base.facts.interrupts.as_mut().unwrap();
            contract.harts = (0..harts).collect();
            let placement = base.facts.placement.as_mut().unwrap();
            let task_template = placement
                .range
                .iter()
                .find(|rule| rule.range[0].starts_with("__runtime_stack_hart"))
                .unwrap()
                .clone();
            let isr_template = placement
                .range
                .iter()
                .find(|rule| rule.range[0].starts_with("__runtime_isr_stack_hart"))
                .unwrap()
                .clone();
            placement
                .range
                .retain(|rule| !rule.range[0].ends_with("stack_bottom"));
            for hart in 0..harts {
                for (stack, template) in
                    [(Stack::Main, &task_template), (Stack::Isr, &isr_template)]
                {
                    let mut rule = template.clone();
                    let StackBounds { bottom, top } = StackBounds::runtime(hart, stack);
                    rule.range = [bottom, top];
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
                .find(|rule| rule.range[0] == format!("__runtime_stack_hart{last}_bottom"))
                .unwrap();
            assert_eq!(rule.bytes, None);
            for hart in 0..harts {
                assert!(
                    environment.contains(&(
                        format!("OPEN_RADIO_STACK_HART{hart}_BYTES"),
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

    const TEMPLATE: &str = "max_move_bytes = 4096\nmax_copy_bytes = 512\nmax_future_own_bytes = 512\n\
        analysis_stack_bytes = 8192\n\
        isr_stack_guard_bytes = { 0 = 4096, 1 = 1024 }\n\
        [core.0.stack]\nroot = 'runtime_main'\n\
        [core.0.interrupt_stack]\n\
        [core.1.stack]\nlaunch = 'declared'\nroot = 'runtime_secondary_main_h1'\n\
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
        let policy = raw.for_image(&[ImageHart::plain(0)]).unwrap();
        assert_eq!(policy.unused_task_cores(), [1]);
        assert_eq!(policy.unused_interrupt_cores(), [1]);
        assert_eq!(policy.used_harts(), 0b01);
        let environment = policy.runtime_environment();
        for stack in Stack::ALL {
            assert!(environment.contains(&(stacks::size_environment(1, stack), "0".into())));
        }
        assert_eq!(policy.runtime_stacks().len(), 1);
    }

    #[test]
    fn a_declared_template_is_used_with_the_placeholder_and_its_root() {
        let policy = parse(TEMPLATE)
            .unwrap()
            .for_image(&[0, 1].map(ImageHart::plain))
            .unwrap();
        assert!(policy.unused_task_cores().is_empty());
        assert!(policy.unused_interrupt_cores().is_empty());
        assert_eq!(policy.used_harts(), 0b11);
        let roots = policy.runtime_stacks();
        assert_eq!(roots.len(), 2);
        assert_eq!(roots[1].root, "runtime_secondary_main_h1");
        let environment = policy.runtime_environment();
        assert!(environment.contains(&("OPEN_RADIO_STACK_HART1_BYTES".into(), "8192".into())));
        // The interrupt stack takes the layout's analysis placeholder.
        assert!(
            !environment
                .iter()
                .any(|(key, _)| key == "OPEN_RADIO_ISR_STACK_HART1_BYTES")
        );
        let profile = policy
            .runtime_profile(&crate::Profile::tracked("esp32s31").unwrap())
            .unwrap();
        assert_eq!(profile.facts.interrupts.as_ref().unwrap().harts, [0, 1]);
    }

    #[test]
    fn what_an_image_says_of_one_hart_s_stacks_is_read_for_no_other() {
        let mut first = ImageHart::plain(0);
        first.region = Some(RuntimeRegion::Sram);
        first.isr_stack.size = StackSize::Declared { bytes: 8192 };
        let mut second = ImageHart::plain(1);
        second.stack = ImageStack {
            size: StackSize::Proven {
                margin_percent: Some(0),
            },
            guard: StackGuard::Declined,
        };
        let source = TEMPLATE.replace(
            "[core.0.stack]",
            "stack_margin_percent = 10\nstack_guard_bytes = { 0 = 1024, 1 = 1024 }\n[core.0.stack]",
        );
        let policy = parse(&source).unwrap().for_image(&[first, second]).unwrap();
        let margins = |stack| [0, 1].map(|hart| policy.margin_percent(hart, stack).unwrap());
        assert_eq!(margins(Stack::Main), [10, 0]);
        assert_eq!(margins(Stack::Isr), [10, 10]);
        let guards = |stack| [0, 1].map(|hart| policy.guard_bytes(hart, stack).unwrap());
        assert_eq!(guards(Stack::Main), [1024, 0]);
        assert_eq!(guards(Stack::Isr), [4096, 1024]);
        let environment = policy.runtime_environment();
        for (key, value) in [
            (STACK_GUARDS_ENV, "1"),
            (ISR_STACK_GUARDS_ENV, "3"),
            ("OPEN_RADIO_STACK_HART0_REGION", "sram"),
        ] {
            assert!(environment.contains(&(key.into(), value.into())), "{key}");
        }
        let region = |key: &str| environment.iter().any(|(name, _)| name == key);
        assert!(!region("OPEN_RADIO_STACK_HART1_REGION"));
        // A section's word is its rule's region, and no other's.
        let sections = ImageSections {
            bss: Some(RuntimeRegion::Sram),
            ..ImageSections::default()
        };
        let placed = policy.clone().with_image_sections(sections);
        assert!(
            placed
                .runtime_environment()
                .contains(&("OPEN_RADIO_SECTION_BSS_REGION".into(), "sram".into()))
        );
        let ranges = placed
            .runtime_profile(&crate::Profile::tracked("esp32s31").unwrap())
            .unwrap()
            .facts
            .placement
            .unwrap()
            .range;
        let of = |section| {
            ranges
                .iter()
                .find(|rule| rule.standard == Some(section))
                .unwrap()
                .region
        };
        assert_eq!(
            [of(StandardSection::Data), of(StandardSection::Bss)],
            [RegionName::Psram, RegionName::Sram]
        );
        // Each hart's rule holds its stack to its own region.
        let profile = policy
            .runtime_profile(&crate::Profile::tracked("esp32s31").unwrap())
            .unwrap();
        let ranges = profile.facts.placement.unwrap().range;
        let regions = [0, 1].map(|hart| {
            let StackBounds { bottom, top } = StackBounds::runtime(hart, Stack::Main);
            let names = [bottom, top];
            ranges
                .iter()
                .find(|rule| rule.range == names)
                .unwrap()
                .region
        });
        assert_eq!(regions, [RegionName::Sram, RegionName::Psram]);
    }

    #[test]
    fn a_declared_hart_without_a_template_or_policy_is_refused() {
        let unused = TEMPLATE
            .replace(
                "launch = 'declared'\nroot = 'runtime_secondary_main_h1'\n",
                "unused = true\n",
            )
            .replace(
                "[core.1.interrupt_stack]\nlaunch = 'declared'\n",
                "[core.1.interrupt_stack]\nunused = true\n",
            );
        let policy = parse(&unused).unwrap();
        assert!(policy.for_image(&[0, 1].map(ImageHart::plain)).is_err());
        assert!(policy.for_image(&[ImageHart::plain(0)]).is_ok());
        assert!(
            parse(TEMPLATE)
                .unwrap()
                .for_image(&[0, 2].map(ImageHart::plain))
                .is_err()
        );
    }

    #[test]
    fn a_template_needs_both_stacks() {
        for refused in [
            TEMPLATE.replace("[core.1.interrupt_stack]\nlaunch = 'declared'\n", "[core.1.interrupt_stack]\n"),
            TEMPLATE.replace("root = 'runtime_secondary_main_h1'\n", "root = 'runtime_secondary_main_h1'\nlaunch_bytes = 8192\n"),
            TEMPLATE.replace("root = 'runtime_main'\n[core.0.interrupt_stack]\n", "root = 'runtime_main'\nlaunch = 'declared'\n[core.0.interrupt_stack]\nlaunch = 'declared'\n"),
            TEMPLATE.replace("launch = 'declared'\nroot", "launch = 'eager'\nroot"),
        ] {
            assert!(parse(&refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn the_chip_policy_holds_hart_1_as_a_template() {
        let fs = oer_host_os_files::Memory::new();
        let path = Path::new("/repository/soc/espressif/esp32s31/decisions/stack.toml");
        fs.put(
            path,
            include_bytes!("../../../../soc/espressif/esp32s31/decisions/stack.toml"),
        )
        .unwrap();
        let policy = StackPolicy::load(&fs, path).unwrap();
        assert_eq!(policy.used_harts(), 0b01);
        let template = policy.core[&1].stack.template().unwrap();
        assert_eq!(template.root, "runtime_secondary_main_h1");
        let declared = policy.for_image(&[0, 1].map(ImageHart::plain)).unwrap();
        assert_eq!(declared.used_harts(), 0b11);
        assert!(declared.runtime_environment().contains(&(
            "OPEN_RADIO_STACK_HART1_BYTES".into(),
            declared.analysis_stack_bytes().unwrap().to_string()
        )));
    }
}
