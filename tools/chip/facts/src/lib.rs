//! The facts of the Espressif chips, in one layered model.
//!
//! Each fact has one layer (README): the family
//! (`chips/family/facts/layers/family.toml`), the chip
//! (`chips/<id>/facts/chip.toml`), the module that carries it
//! (`chips/<id>/facts/modules/`) and the board that carries the module
//! (`chips/<id>/facts/boards/`). A layer `extends` the layers below it
//! ([`resolve`]); [`load`] resolves a chip from its board and
//! [`Facts::from_table`] reads the result, derives what follows from it
//! (the PSRAM and flash sizes from the module, `runtime-psram`, the rules of
//! each of the chip's harts) and checks it. Nothing here touches hardware or the
//! file system: a [`Source`] reads the files.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        clippy::else_if_without_else,
        clippy::unwrap_in_result,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

extern crate alloc;

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use oer_portable_riscv_isa::{Isa, Xlen};
use serde::Deserialize;
use toml::{Table, Value};

mod isr_stack;
mod layers;
mod model;
pub mod partitions;
mod pma;
mod rom;
pub mod roots;
pub mod sections;
pub mod stacks;
pub mod tracked;
mod vectors;

pub use isr_stack::{IsrStackAllocation, isr_stack_with_margin};
pub use layers::{Layers, Source, chain, resolve};
pub use model::*;
pub use partitions::{Partition, PartitionFlags, PartitionKind, PartitionTable};
pub use pma::{PMA_ADDRESS_INDEX, Pma, PmaEntry, PmaWindow, PmaWrite};
pub use vectors::Vectors;

/// Format of every layer file.
pub const SCHEMA: u32 = 2;

/// The keys of a chip layer that hold the image registry, not facts
/// (`oer-tools-chip-profile` reads them): a caller takes them out of the resolved
/// table before [`Facts::from_table`].
pub const REGISTRY: &[&str] = &["packages"];

/// The bytes of the boot's stage word ([`Facts::boot_stage_word`]).
const BOOT_STAGE_WORD_BYTES: u32 = 4;

/// Why the facts are refused.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Error(String);

impl core::fmt::Display for Error {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl core::error::Error for Error {}

impl From<String> for Error {
    fn from(message: String) -> Self {
        Self(message)
    }
}

impl From<&str> for Error {
    fn from(message: &str) -> Self {
        Self(message.to_string())
    }
}

pub type Result<T> = core::result::Result<T, Error>;

/// The platform data directory of chip `id`, relative to the root: its
/// chip layer, modules, boards, stack policy, partitions and ROM function
/// summaries.
pub fn platform_dir(id: &str) -> String {
    format!("chips/{id}/facts")
}

/// The chip layer of `id`, relative to the root.
pub fn chip_file(id: &str) -> String {
    format!("{}/chip.toml", platform_dir(id))
}

/// A chip or family identifier: a lowercase ASCII letter, then lowercase
/// letters, digits or hyphens.
pub fn valid_identifier(id: &str) -> bool {
    id.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

/// The top layer of chip `id`: its board, or its chip layer for a chip
/// without one. A chip has at most one board until its images name theirs.
pub fn top_layer(source: &mut dyn Source, id: &str) -> Result<String> {
    let directory = format!("{}/boards", platform_dir(id));
    let mut boards: Vec<String> = source
        .files(&directory)?
        .into_iter()
        .filter(|name| name.ends_with(".toml"))
        .collect();
    boards.sort();
    match boards.as_slice() {
        [] => Ok(chip_file(id)),
        [board] => Ok(format!("{directory}/{board}")),
        boards => Err(format!(
            "chip `{id}` has boards {}; an image names none yet, so a chip has one",
            boards.join(", ")
        )
        .into()),
    }
}

/// The resolved layers of chip `id`, from its top layer down; the chain
/// includes the chip's own layer.
pub fn load(source: &mut dyn Source, id: &str) -> Result<Layers> {
    let top = top_layer(source, id)?;
    let layers = resolve(source, &top)?;
    let chip = chip_file(id);
    if !layers.files.contains(&chip) {
        return Err(format!("{top} does not extend {chip}").into());
    }
    Ok(layers)
}

/// The resolved facts of one chip.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Facts {
    /// The chip id: lowercase, as in paths, package names and evidence.
    pub id: String,
    /// The family whose shared code the chip uses: a `family` package
    /// declaring this id builds for, and may be used by, every chip of it.
    pub family: String,
    /// The ISA of the chip's harts in the standard's naming, such as
    /// `rv32imafc_zicsr_zifencei`: the RV32I base, its single-letter
    /// extensions and its multi-letter ones, each after `_`.
    pub isa: String,
    /// The harts' non-standard extensions beside [`Facts::isa`], by the
    /// names the vendor's toolchain gives them (`xesploop`): facts of the
    /// hart that no tool of ours decodes.
    pub vendor_extensions: Vec<String>,
    /// The Rust target triple of its firmware: a bare-metal RV32 target
    /// whose single-letter extensions the harts' ISA holds.
    pub rust_target: String,
    /// How the chip's images start: [`Boot::Staged`].
    pub boot: Boot,
    /// The `--chip` value of `espflash`.
    pub espflash_chip: String,
    /// Silicon revisions the repository's models and pins describe.
    pub revisions: Vec<String>,
    /// What the chip has.
    pub properties: Properties,
    /// Explicit LP-fast startup policy for profiles that configure this root.
    pub lp_fast_source: Option<LpFastSource>,
    /// Where the chip's images lie in flash: the image pipeline encodes
    /// for it, and every flash writes there. `None` for a chip that has no
    /// images yet.
    pub flash: Option<FlashMap>,
    /// The address map images are checked against; `None` for a chip whose
    /// images are not checked by address.
    pub memory: Option<Memory>,
    /// The interrupt contract the interrupt-stack check reads.
    pub interrupts: Option<InterruptContract>,
    /// The image's interrupt layout, on a chip that has an application entry.
    pub interrupt_layout: Option<InterruptLayout>,
    /// The ROM the stack analyses read; `None` for a chip without a pinned
    /// ROM ELF.
    pub rom: Option<Rom>,
    /// The placement contract the placement check reads, with the rules of
    /// the chip's harts.
    pub placement: Option<Placement>,
    /// How code reaches a core other than core 0; a chip with more than one
    /// core names it.
    pub core_start: Option<CoreStart>,
    /// The family's PMA CSRs a secondary hart's entry programs.
    pub pma: Option<PmaCsrs>,
    /// What a secondary hart's generated entry sets up; a chip with more
    /// than one core names it.
    pub hart_entry: Option<HartEntry>,
    /// The staged boot's host contract; a chip with images names it.
    pub staged: Option<StagedBoot>,
    /// What the pinned second-stage bootloader keeps for itself.
    pub boot_chain: Option<BootChain>,
    /// Where the host reads why the chip last reset; `None` for a chip whose
    /// stand cannot prove a power loss.
    pub reset_cause: Option<ResetCause>,
    /// Demangled function-name patterns the reachability report of every
    /// image watches.
    pub observed_functions: Vec<String>,
    /// The module that carries the chip.
    pub module: Option<Module>,
    /// The board that carries the module.
    pub board: Option<Board>,
}

/// The facts as the layers state them, before what follows from them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Stated {
    id: String,
    family: String,
    isa: String,
    vendor_extensions: Vec<String>,
    rust_target: String,
    boot: Boot,
    espflash_chip: String,
    revisions: Vec<String>,
    properties: Properties,
    lp_fast_source: Option<LpFastSource>,
    flash: Option<StatedFlash>,
    memory: Option<StatedMemory>,
    interrupts: Option<InterruptContract>,
    interrupt_layout: Option<InterruptLayout>,
    rom: Option<Rom>,
    placement: Option<Placement>,
    core_start: Option<CoreStart>,
    pma: Option<PmaCsrs>,
    hart_entry: Option<HartEntry>,
    staged: Option<StagedBoot>,
    sections: Option<Vec<sections::Section>>,
    link: Option<sections::Link>,
    boot_chain: Option<BootChain>,
    reset_cause: Option<ResetCause>,
    observed_functions: Vec<String>,
    module: Option<Module>,
    board: Option<Board>,
}

/// The chip's `[flash]`: the module states the flash's size.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct StatedFlash {
    bootloader: u32,
    partition_table: u32,
    partitions: String,
    application_encoding: StatedEncoding,
    bootloader_mode: FlashMode,
    start: Start,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct StatedEncoding {
    mode: FlashMode,
    frequency_mhz: u32,
}

/// The chip's `[memory]`: the module states the PSRAM's size.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct StatedMemory {
    internal_sram: Region,
    flash_xip: Region,
    psram_origin: Option<u32>,
    retained: Option<Region>,
    stacks: RuntimeRegion,
    sections: StandardSections,
    attributes: alloc::collections::BTreeMap<RegionName, Attributes>,
}

impl Facts {
    /// The address of the boot's stage word
    /// (`oer_chips_family_platform_layout::boot_stage`): the last word of the
    /// retained memory below the boot chain's reserved tail. None for a chip
    /// without retained memory or a boot chain; [`Memory::validate`] admits
    /// no tail that leaves no room for it.
    pub fn boot_stage_word(&self) -> Option<u32> {
        let retained = self.memory.as_ref()?.retained?;
        let tail = self.boot_chain.as_ref()?.retained_reserved_tail;
        retained
            .end()
            .checked_sub(tail)?
            .checked_sub(BOOT_STAGE_WORD_BYTES)
            .filter(|word| *word >= retained.origin())
    }

    /// The facts of chip `id` from its resolved `table` (whose top layer is
    /// `origin`, for messages): every fact key, and no other. `source` reads
    /// the files a fact names: the flash's partition table.
    pub fn from_table(
        source: &mut dyn Source,
        id: &str,
        origin: &str,
        mut table: Table,
    ) -> Result<Self> {
        let at = |error: Error| Error::from(format!("{origin}: {error}"));
        if let Some(harts) = table
            .get("interrupts")
            .and_then(|v| v.get("harts"))
            .and_then(Value::as_array)
        {
            let count = i64::try_from(harts.len()).map_err(|_| at("too many harts".into()))?;
            if let Some(properties) = table.get_mut("properties").and_then(Value::as_table_mut) {
                if let Some(stated) = properties.get("cores")
                    && stated.as_integer() != Some(count)
                {
                    return Err(at("properties.cores disagrees with interrupts.harts".into()));
                }
                properties.insert("cores".into(), Value::Integer(count));
            }
        }
        // The interrupt stacks' guards are the stack policy's (`stack.toml`),
        // which writes them into an image's profile: a chip does not state them.
        if table
            .get("interrupts")
            .is_some_and(|interrupts| interrupts.get("isr-stack-guard-bytes").is_some())
        {
            return Err(at(
                "interrupts.isr-stack-guard-bytes is the stack policy's, not a chip fact".into(),
            ));
        }
        sections::resolve_spans(&mut table).map_err(at)?;
        expand_rules(&mut table).map_err(at)?;
        let stated: Stated = table
            .try_into()
            .map_err(|error| at(format!("{error}").into()))?;
        Self::derive(stated, source)
            .and_then(|facts| facts.check(id))
            .map_err(at)
    }

    fn derive(stated: Stated, source: &mut dyn Source) -> Result<Self> {
        let module = stated.module;
        let flash = stated
            .flash
            .map(|flash| {
                let module = module.as_ref().ok_or(
                    "`[flash]` encodes the module's flash size, and no layer names a `[module]`",
                )?;
                let text = source.read(&flash.partitions)?;
                let flash_bytes = u64::from(module.flash.size_mib) << 20;
                Ok::<_, Error>(FlashMap {
                    bootloader: flash.bootloader,
                    partition_table: flash.partition_table,
                    partitions: PartitionTable::of(&flash.partitions, &text, flash_bytes)?,
                    application_encoding: FlashSettings {
                        mode: flash.application_encoding.mode,
                        frequency_mhz: flash.application_encoding.frequency_mhz,
                        size_mib: module.flash.size_mib,
                    },
                    bootloader_mode: flash.bootloader_mode,
                    start: flash.start,
                })
            })
            .transpose()?;
        let psram_bytes = module
            .as_ref()
            .and_then(|module| module.psram)
            .map(|psram| {
                psram
                    .size_mib
                    .checked_mul(1 << 20)
                    .ok_or_else(|| Error::from("the module's PSRAM size overflows u32"))
            })
            .transpose()?;
        let memory = stated
            .memory
            .map(|memory| {
                let psram = match (memory.psram_origin, psram_bytes) {
                    (Some(origin), Some(length)) => {
                        origin
                            .checked_add(length)
                            .ok_or("the module's PSRAM ends past the address space")?;
                        Some(Region::new(origin, length)?)
                    }
                    (None, None) => None,
                    (Some(_), None) => {
                        return Err(Error::from(
                            "`[memory] psram-origin` maps a PSRAM the module does not fit",
                        ));
                    }
                    (None, Some(_)) => {
                        return Err(Error::from(
                            "the module fits PSRAM, and `[memory]` names no `psram-origin`",
                        ));
                    }
                };
                let runtime_psram = match (psram, &stated.staged) {
                    (Some(psram), Some(staged)) => {
                        let probe = staged.bootstrap_psram_bytes;
                        if probe >= psram.length() {
                            return Err(format!(
                                "the bootstrap's {probe:#x}-byte PSRAM probe page leaves no \
                                 room in {:#x} bytes of PSRAM",
                                psram.length()
                            )
                            .into());
                        }
                        let origin = psram
                            .origin()
                            .checked_add(probe)
                            .ok_or("runtime PSRAM origin overflows u32")?;
                        let length = psram
                            .length()
                            .checked_sub(probe)
                            .ok_or("bootstrap probe exceeds PSRAM")?;
                        Some(Region::new(origin, length)?)
                    }
                    _ => None,
                };
                let internal = memory.internal_sram;
                let bootstrap_sram = match &stated.boot_chain {
                    Some(chain) => {
                        let end = chain.application_sram_end;
                        if end <= internal.origin() || end > internal.end() {
                            return Err(format!(
                                "`[boot-chain] application-sram-end` {end:#010x} must lie in the \
                                 internal SRAM {:#010x}..{:#010x}",
                                internal.origin(),
                                internal.end()
                            )
                            .into());
                        }
                        Region::new(
                            internal.origin(),
                            end.checked_sub(internal.origin())
                                .ok_or("application SRAM end precedes its origin")?,
                        )?
                    }
                    None => internal,
                };
                Ok(Memory {
                    internal_sram: internal,
                    sram: internal,
                    bootstrap_sram,
                    flash_xip: memory.flash_xip,
                    psram,
                    runtime_psram,
                    retained: memory.retained,
                    stacks: memory.stacks,
                    sections: memory.sections,
                    attributes: memory.attributes,
                })
            })
            .transpose()?;
        Ok(Self {
            id: stated.id,
            family: stated.family,
            isa: stated.isa,
            vendor_extensions: stated.vendor_extensions,
            rust_target: stated.rust_target,
            boot: stated.boot,
            espflash_chip: stated.espflash_chip,
            revisions: stated.revisions,
            properties: stated.properties,
            lp_fast_source: stated.lp_fast_source,
            flash,
            memory,
            interrupts: stated.interrupts,
            interrupt_layout: stated.interrupt_layout,
            rom: stated.rom,
            placement: stated.placement,
            core_start: stated.core_start,
            pma: stated.pma,
            hart_entry: stated.hart_entry,
            staged: match (stated.staged, &stated.sections) {
                (None, _) => None,
                (Some(staged), Some(_))
                    if staged.entry_loop_step_bytes != sections::ENTRY_LOOP_STEP_BYTES =>
                {
                    return Err(format!(
                        "`[staged] entry-loop-step-bytes` is {}, but the entries' loops move \
                         words of {} bytes",
                        staged.entry_loop_step_bytes,
                        sections::ENTRY_LOOP_STEP_BYTES
                    )
                    .into());
                }
                (Some(staged), Some(sections)) => {
                    let layout = sections::Layout {
                        sections: sections.clone(),
                        link: stated
                            .link
                            .ok_or("`[staged]` needs the family's `[link]`")?,
                    };
                    layout.check()?;
                    Some(StagedBoot {
                        zeroed_inputs: layout.zeroed_inputs(),
                        ..staged
                    })
                }
                (Some(_), None) => {
                    return Err("`[staged]` needs the family's `[[sections]]`".into());
                }
            },
            boot_chain: stated.boot_chain,
            reset_cause: stated.reset_cause,
            observed_functions: stated.observed_functions,
            module,
            board: stated.board,
        })
    }

    fn check(self, id: &str) -> Result<Self> {
        if self.id != id {
            return Err(format!("the layers name chip `{}`", self.id).into());
        }
        if self.boot != Boot::Staged {
            return Err(format!(
                "names boot `{:?}`; a chip's images boot staged, the ESP-IDF bootloader \
                 boots only the firmware catalog's images",
                self.boot
            )
            .into());
        }
        if !valid_identifier(&self.family) {
            return Err(format!("names invalid family `{}`", self.family).into());
        }
        let harts = match Isa::parse(&self.isa) {
            Ok(isa) if isa.xlen() == Xlen::Rv32 => isa,
            _ => return Err(format!("names invalid ISA `{}`", self.isa).into()),
        };
        if let Some(name) = self.vendor_extensions.iter().find(|name| {
            !(name.len() > 1
                && name.starts_with('x')
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()))
        }) {
            return Err(format!(
                "names vendor extension `{name}`: a non-standard extension is `x` and lowercase \
                 letters or digits"
            )
            .into());
        }
        // The target's letters are an ISA string after `rv32`: read by the
        // same reader into the same set, and held by the harts.
        let target = self
            .rust_target
            .strip_prefix("riscv32")
            .and_then(|rest| rest.strip_suffix("-unknown-none-elf"))
            .map(|letters| format!("rv32{letters}"));
        let within = target.as_deref().map(Isa::parse).is_some_and(|read| {
            read.is_ok_and(|target| {
                target.base() == harts.base()
                    && target.unknown().next().is_none()
                    && harts.held().includes(target.held())
            })
        });
        if !within {
            return Err(format!(
                "Rust target `{}` is no bare-metal RV32 target within ISA `{}`",
                self.rust_target, self.isa
            )
            .into());
        }
        if let Some(interrupts) = &self.interrupts {
            interrupts.validate()?;
        }
        if let Some(memory) = &self.memory {
            memory.validate(self.boot_chain.as_ref(), self.rom.as_ref())?;
        }
        if let Some(placement) = &self.placement {
            let memory = self
                .memory
                .as_ref()
                .ok_or("`[placement]` names regions of a `[memory]` map the chip lacks")?;
            placement.validate(memory)?;
        }
        if let Some(rom) = &self.rom {
            rom.validate_functions()?;
        }
        if let Some(rom) = &self.rom
            && !self.revisions.contains(&rom.revision)
        {
            return Err(format!(
                "the ROM of revision `{}` is not of a revision the chip names",
                rom.revision
            )
            .into());
        }
        if (self.properties.cores > 1) != self.core_start.is_some() {
            return Err(
                "`[core-start]` is named by exactly the chips with more than one core".into(),
            );
        }
        if (self.properties.cores > 1) != self.hart_entry.is_some() {
            return Err(
                "`[hart-entry]` is named by exactly the chips with more than one core".into(),
            );
        }
        if self.hart_entry.is_some() {
            Pma::of(&self)?;
        }
        let mut observed = alloc::collections::BTreeSet::new();
        for pattern in &self.observed_functions {
            if pattern.trim().is_empty() || !observed.insert(pattern) {
                return Err(
                    format!("empty or duplicate observed function pattern: {pattern:?}").into(),
                );
            }
        }
        Ok(self)
    }
}

/// Expand the placement rules of the chip's harts and lines: a rule with
/// `per-hart = true` stands once for each hart, `{hart}` replaced by its
/// number, a rule with `bytes-per-hart` has `bytes` of that many for each
/// hart, a rule with `per-line = true` numbers `{n}` by every vector-entry
/// line, 1 to `[interrupts] lines` less one, and a range rule's region
/// `stacks` is the region `[memory] stacks` names.
fn expand_rules(table: &mut Table) -> Result<()> {
    let stacks = table
        .get("memory")
        .and_then(|memory| memory.get(STACKS))
        .cloned();
    let interrupts = table.get("interrupts");
    let harts: Option<Vec<i64>> = interrupts
        .and_then(|interrupts| interrupts.get("harts"))
        .and_then(Value::as_array)
        .map(|harts| harts.iter().filter_map(Value::as_integer).collect());
    let lines = interrupts
        .and_then(|interrupts| interrupts.get("lines"))
        .and_then(Value::as_integer);
    let Some(Value::Table(placement)) = table.get_mut("placement") else {
        return Ok(());
    };
    for kind in ["range", "symbol", "stack-swap"] {
        let Some(Value::Array(rules)) = placement.get_mut(kind) else {
            continue;
        };
        let mut expanded = Vec::with_capacity(rules.len());
        for mut rule in core::mem::take(rules) {
            let Some(fields) = rule.as_table_mut() else {
                expanded.push(rule);
                continue;
            };
            // A hart's stack: its bounds are the stack's names
            // ([`stacks::symbol`]), with the hart a per-hart rule numbers.
            if kind == "range"
                && let Some(stack) = fields.remove("stack")
            {
                let stack: stacks::Stack = stack
                    .try_into()
                    .map_err(|_| "a `[placement] range` rule's `stack` is `main` or `isr`")?;
                let bound = |symbol| Value::String(stacks::symbol("{hart}", symbol));
                fields.insert(
                    "range".to_string(),
                    Value::Array(alloc::vec![
                        bound(stacks::Symbol::Bottom(stack)),
                        bound(stacks::Symbol::Top(stack)),
                    ]),
                );
            }
            if kind == "range" && fields.get("region").and_then(Value::as_str) == Some(STACKS) {
                let region = stacks.clone().ok_or(
                    "a `[placement] range` rule in region `stacks` needs `[memory] stacks`",
                )?;
                fields.insert("region".to_string(), region);
            }
            match fields.remove("per-line") {
                None => {}
                Some(Value::Boolean(true)) => {
                    if fields.contains_key("numbers") {
                        return Err(format!(
                            "a per-line `[placement] {kind}` rule takes its numbers from the lines"
                        )
                        .into());
                    }
                    let last = lines
                        .filter(|&lines| lines > 1)
                        .ok_or_else(|| {
                            Error::from(format!(
                                "a per-line `[placement] {kind}` rule needs `[interrupts] lines`"
                            ))
                        })?
                        .checked_sub(1)
                        .ok_or("interrupt line count has no vector-entry line")?;
                    fields.insert(
                        "numbers".to_string(),
                        Value::Array(alloc::vec![Value::Integer(1), Value::Integer(last)]),
                    );
                }
                Some(_) => {
                    return Err(
                        format!("a `[placement] {kind}` rule's `per-line` is not `true`").into(),
                    );
                }
            }
            let per_hart = fields.remove("per-hart");
            let bytes_per_hart = fields.remove("bytes-per-hart");
            if per_hart.is_none() && bytes_per_hart.is_none() {
                expanded.push(rule);
                continue;
            }
            let harts = harts.as_ref().ok_or_else(|| {
                Error::from(format!(
                    "a per-hart `[placement] {kind}` rule needs `[interrupts] harts`"
                ))
            })?;
            if let Some(bytes) = bytes_per_hart {
                let bytes = bytes
                    .as_integer()
                    .and_then(|bytes| bytes.checked_mul(i64::try_from(harts.len()).ok()?))
                    .ok_or_else(|| {
                        Error::from(format!(
                            "a `[placement] {kind}` rule's `bytes-per-hart` is not a size"
                        ))
                    })?;
                fields.insert("bytes".to_string(), Value::Integer(bytes));
            }
            match per_hart {
                None => expanded.push(rule),
                Some(Value::Boolean(true)) => {
                    for &hart in harts {
                        let mut each = with_hart(&rule, &format!("{hart}"));
                        // The rule names its hart: an image that does not run
                        // it drops the rule with the hart's code.
                        if let Some(fields) = each.as_table_mut() {
                            fields.insert("hart".to_string(), Value::Integer(hart));
                        }
                        expanded.push(each);
                    }
                }
                Some(_) => {
                    return Err(
                        format!("a `[placement] {kind}` rule's `per-hart` is not `true`").into(),
                    );
                }
            }
        }
        *rules = expanded;
    }
    Ok(())
}

/// The `[memory]` key, and the region a range rule names by it, of the
/// region the task stacks lie in.
const STACKS: &str = "stacks";

/// `value` with `{hart}` replaced by `hart` in every string.
fn with_hart(value: &Value, hart: &str) -> Value {
    match value {
        Value::String(text) => Value::String(text.replace("{hart}", hart)),
        Value::Array(values) => {
            Value::Array(values.iter().map(|value| with_hart(value, hart)).collect())
        }
        Value::Table(table) => Value::Table(
            table
                .iter()
                .map(|(key, value)| (key.clone(), with_hart(value, hart)))
                .collect(),
        ),
        other => other.clone(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The tracked facts of `id`.
    pub(crate) fn tracked(id: &str) -> Facts {
        let layers = load(&mut tracked::Tracked, id).expect("the tracked layers resolve");
        let mut table = layers.table.clone();
        for registry in REGISTRY {
            table.remove(*registry);
        }
        Facts::from_table(&mut tracked::Tracked, id, layers.top(), table)
            .expect("the tracked facts load")
    }

    /// The one file a synthetic chip's facts name: its partition table,
    /// `p.csv`.
    struct PartitionCsv;

    impl Source for PartitionCsv {
        fn read(&mut self, path: &str) -> Result<String> {
            match path {
                "p.csv" => Ok("otadata, data, ota, 0x9000, 0x2000\n\
                               factory, app, factory, 0x10000, 0x100000\n"
                    .into()),
                other => Err(format!("{other} is not a synthetic file").into()),
            }
        }

        fn files(&mut self, _: &str) -> Result<Vec<String>> {
            Ok(Vec::new())
        }
    }

    fn facts(text: &str) -> Result<Facts> {
        let table: Table = toml::from_str(text).expect("valid TOML");
        Facts::from_table(&mut PartitionCsv, "chip-x", "chip.toml", table)
    }

    const CHIP: &str = "id = 'chip-x'\nobserved-functions = []\nfamily = 'f'\nisa = 'rv32imac'\n\
        vendor-extensions = []\nrust-target = 'riscv32imac-unknown-none-elf'\nboot = 'staged'\nespflash-chip = 'x'\n\
        revisions = []\n[properties]\nwifi-bands = []\nbluetooth = []\nieee802154 = false\n\
        cores = 1\n";

    #[test]
    fn the_lp_fast_source_reads_xtal_alone() {
        assert_eq!(
            toml::Value::String("xtal".into()).try_into::<LpFastSource>(),
            Ok(LpFastSource::Xtal)
        );
        for unsupported in ["rc-fast", "2", "3"] {
            assert!(
                toml::Value::String(unsupported.into())
                    .try_into::<LpFastSource>()
                    .is_err()
            );
        }
    }

    #[test]
    fn a_staged_boot_without_the_family_s_sections_is_refused() {
        let mut table = load(&mut tracked::Tracked, "esp32s31").unwrap().table;
        for registry in REGISTRY {
            table.remove(*registry);
        }
        table.remove("sections");
        let error = Facts::from_table(
            &mut tracked::Tracked,
            "esp32s31",
            "chip.toml",
            table.clone(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("no bounded span"), "{error}");
        table.remove("placement");
        let error =
            Facts::from_table(&mut tracked::Tracked, "esp32s31", "chip.toml", table).unwrap_err();
        assert!(error.to_string().contains("`[[sections]]`"), "{error}");
    }

    #[test]
    fn interrupt_contract_requires_an_explicit_boot_hart() {
        let mut table = load(&mut tracked::Tracked, "esp32s31").unwrap().table;
        for registry in REGISTRY {
            table.remove(*registry);
        }
        table
            .get_mut("interrupts")
            .unwrap()
            .as_table_mut()
            .unwrap()
            .remove("boot-hart");
        let error =
            Facts::from_table(&mut tracked::Tracked, "esp32s31", "chip.toml", table).unwrap_err();
        assert!(error.to_string().contains("boot-hart"), "{error}");
    }

    #[test]
    fn the_tracked_chips_resolve_from_their_boards() {
        {
            let (id, board, module, revision) = (
                "esp32s31",
                "ESP32-S31-Function-CoreBoard-1",
                "ESP32-S31-WROOM-3-N16R16",
                "rev0",
            );
            let layers = load(&mut tracked::Tracked, id).expect("the layers resolve");
            assert_eq!(
                layers.files.len(),
                5,
                "{id}: family, chip, ROM, module, board"
            );
            assert_eq!(
                layers.files[2],
                format!("chips/{id}/facts/rom-{revision}.toml")
            );
            assert!(layers.top().contains("/boards/"), "{id}");
            let facts = tracked(id);
            assert_eq!(
                facts.board.as_ref().map(|board| board.name.as_str()),
                Some(board)
            );
            assert_eq!(
                facts.module.as_ref().map(|module| module.name.as_str()),
                Some(module)
            );
            assert_eq!(facts.family, "espressif");
            assert!(!facts.observed_functions.is_empty());
            assert_eq!(
                facts.rom.as_ref().map(|rom| rom.revision.as_str()),
                Some(revision)
            );
        }
    }

    /// The image owns the whole internal SRAM; the bootstrap's SRAM as the
    /// layouts have linked it ends at the boot chain's reserve, clear of the
    /// ROM's data.
    #[test]
    fn the_image_owns_the_internal_sram_and_the_bootstrap_ends_below_the_reserves() {
        {
            let (id, bootstrap, data) = (
                "esp32s31",
                Region::new(0x2f00_0000, 0x0007_afc0).expect("valid region"),
                0x2f07_e600,
            );
            let facts = tracked(id);
            let memory = facts.memory.as_ref().expect("memory");
            assert_eq!(memory.sram, memory.internal_sram, "{id}");
            assert_eq!(memory.bootstrap_sram, bootstrap, "{id}");
            let rom = facts.rom.as_ref().expect("rom");
            let running: Vec<_> = rom
                .sram
                .iter()
                .filter(|range| range.kept == Kept::Bootstrap)
                .collect();
            assert_eq!(running.len(), 1, "{id}");
            assert_eq!(
                (running[0].start, running[0].end),
                (data, memory.internal_sram.end()),
                "{id}"
            );
        }
    }

    #[test]
    fn a_rom_range_kept_until_stage_two_is_refused_in_the_bootstrap_sram() {
        let s31 = tracked("esp32s31");
        let memory = s31.memory.clone().expect("memory");
        let chain = s31.boot_chain.clone().expect("boot chain");
        let rom = s31.rom.clone().expect("rom");
        assert!(memory.validate(Some(&chain), Some(&rom)).is_ok());

        let mut overlapping = rom.clone();
        let data = overlapping
            .sram
            .iter_mut()
            .find(|range| range.kept == Kept::Bootstrap)
            .expect("the ROM's data");
        data.start = memory.bootstrap_sram.end() - 4;
        // Ranges stay in address order: the boot stack ends where the data
        // now starts.
        overlapping.sram.retain(|range| range.kept != Kept::Boot);
        overlapping
            .sram
            .retain(|range| range.kept != Kept::Download);
        let error = memory
            .validate(Some(&chain), Some(&overlapping))
            .expect_err("ROM data in the bootstrap's SRAM");
        assert!(
            error.to_string().contains("until stage two starts"),
            "{error}"
        );

        // A boot stack or a download buffer the image reuses is no conflict.
        let mut reused = rom.clone();
        for range in &mut reused.sram {
            if range.kept != Kept::Bootstrap {
                range.start = range.start.min(memory.bootstrap_sram.end() - 0x100);
            }
        }
        reused.sram.retain(|range| range.kept != Kept::Download);
        assert!(memory.validate(Some(&chain), Some(&reused)).is_ok());

        let mut outside = rom.clone();
        outside.sram[2].end = memory.internal_sram.end() + 4;
        assert!(memory.validate(Some(&chain), Some(&outside)).is_err());
        let mut unordered = rom;
        unordered.sram.swap(0, 2);
        assert!(memory.validate(Some(&chain), Some(&unordered)).is_err());
    }

    #[test]
    fn the_bootstrap_sram_ends_at_the_boot_chain_s_reserve() {
        let base = format!(
            "{CHIP}[memory]\ninternal-sram = {{ origin = 0x1000, length = 0x1000 }}\n\
             flash-xip = {{ origin = 0x10000, length = 0x1000 }}\n\
             retained = {{ origin = 0x20000, length = 0x100 }}\nstacks = 'sram'\n\
             sections = {{ text = 'psram', rodata = 'psram', data = 'psram', bss = 'psram' }}\n\
             [memory.attributes]\n\
             sram = {{ access = 'rwx', kind = 'dma', cached = false }}\n\
             retained = {{ access = 'rwx', kind = 'retained', cached = false }}\n\
             flash-xip = {{ access = 'rx', kind = 'mapped', cached = true }}\n"
        );
        let chain = |end: u32| {
            format!(
                "{base}[boot-chain]\napplication-sram-end = {end:#x}\n\
                 second-stage-loader-start = 0x1800\nretained-reserved-tail = 24\n"
            )
        };
        let reserved = facts(&chain(0x1c00)).expect("a reserve in the internal SRAM");
        let memory = reserved.memory.expect("memory");
        assert_eq!(
            memory.bootstrap_sram,
            Region::new(0x1000, 0xc00).expect("valid region")
        );
        assert_eq!(memory.sram, memory.internal_sram);
        for end in [0x1000, 0x2004] {
            let error = facts(&chain(end)).expect_err("a reserve outside the internal SRAM");
            assert!(
                error.to_string().contains("application-sram-end"),
                "{error}"
            );
        }
        let whole = facts(&base).expect("no boot chain").memory.expect("memory");
        for sram in [whole.sram, whole.bootstrap_sram] {
            assert_eq!(sram, Region::new(0x1000, 0x1000).expect("valid region"));
        }
        let unattributed = base.replace("flash-xip = { access", "flash = { access");
        let error = facts(&unattributed).expect_err("an unmapped region's attributes");
        assert!(error.to_string().contains("memory.attributes"), "{error}");
    }

    #[test]
    fn the_rom_is_of_a_revision_the_chip_names() {
        let rom =
            "[rom]\nrevision = 'rev1'\nelf = 'rom'\nforbidden = []\nfunctions = []\nsram = []\n";
        let error = facts(&format!("{CHIP}{rom}")).expect_err("no such revision");
        assert!(error.to_string().contains("`rev1`"), "{error}");
        let named = CHIP.replace("revisions = []", "revisions = ['rev1']");
        assert!(facts(&format!("{named}{rom}")).is_ok());
    }

    #[test]
    fn the_checks_read_a_region_s_attributes() {
        let s31 = tracked("esp32s31");
        let memory = s31.memory.as_ref().expect("memory");
        let cached: Vec<_> = memory
            .regions()
            .into_iter()
            .filter(|mapped| mapped.attributes.cached())
            .map(|mapped| mapped.name)
            .collect();
        assert_eq!(
            cached,
            [
                RegionName::FlashXip,
                RegionName::RuntimePsram,
                RegionName::Psram
            ]
        );
        let sram = memory.sram;
        let at = memory
            .region_of(u64::from(sram.origin()), u64::from(sram.origin()) + 4)
            .expect("in SRAM");
        assert_eq!(at.name, RegionName::Sram);
        assert!(at.attributes.kind == RegionKind::Dma);
        let runtime = memory.runtime_psram.expect("runtime PSRAM");
        let at = memory
            .region_of(u64::from(runtime.origin()), u64::from(runtime.origin()) + 4)
            .expect("in PSRAM");
        assert_eq!(at.name, RegionName::RuntimePsram);
        assert!(at.attributes.cached() && at.attributes.writable());
        assert_eq!(memory.region(RegionName::Retained), memory.retained);
        assert!(
            memory
                .region_of(u64::from(sram.end()), u64::from(sram.end()) + 4)
                .is_none(),
            "what lies past the internal SRAM is no region of the map"
        );
    }

    #[test]
    fn the_module_sizes_the_flash_and_the_psram_and_the_probe_page_starts_the_runtime() {
        let s31 = tracked("esp32s31");
        let memory = s31.memory.as_ref().expect("memory");
        assert_eq!(
            memory.psram,
            Some(Region::new(0x5000_0000, 16 << 20).expect("valid region"))
        );
        assert_eq!(
            memory.runtime_psram,
            Some(Region::new(0x5001_0000, (16 << 20) - 0x1_0000).expect("valid region"))
        );
        assert_eq!(
            s31.flash
                .as_ref()
                .map(|flash| flash.application_encoding.size_mib),
            Some(16)
        );
    }

    #[test]
    fn a_per_hart_rule_stands_for_each_hart_of_the_chip() {
        let placement = |id: &str| tracked(id).placement.expect("placement");
        let s31 = placement("esp32s31");
        let names = |placement: &Placement| -> Vec<String> {
            placement
                .symbol
                .iter()
                .map(|rule| rule.name.clone())
                .collect()
        };
        assert_eq!(
            names(&s31),
            [
                "_start_trap",
                "_runtime_isr_h0_l{n}",
                "_runtime_isr_h1_l{n}",
                "_runtime_isr_exit",
                "_runtime_mtvt",
                "__rustc::rust_begin_unwind",
                "oer_platform_panic_hook",
            ]
        );
        let mtvt = s31
            .symbol
            .iter()
            .find(|rule| rule.name == "_runtime_mtvt")
            .map(|rule| rule.bytes);
        assert_eq!(mtvt, Some(512));
        // The interrupt stacks are sized at link time: in SRAM, no size fixed.
        let stacks = |placement: &Placement| -> Vec<String> {
            placement
                .range
                .iter()
                .filter(|rule| rule.range[1].contains("isr_stack"))
                .inspect(|rule| assert!(rule.region == RegionName::Sram && rule.bytes.is_none()))
                .map(|rule| rule.range[1].clone())
                .collect()
        };
        assert_eq!(
            stacks(&s31),
            [
                "__runtime_isr_stack_hart0_top",
                "__runtime_isr_stack_hart1_top"
            ]
        );
        assert_eq!(s31.stack_swap.len(), 3);

        let error = facts(&format!(
            "{CHIP}[placement]\nname = 'p'\n\
             symbol = [{{ name = 's{{hart}}', bytes = 4, region = 'sram', presence = 'required', per-hart = true }}]\n"
        ))
        .expect_err("a per-hart rule needs harts");
        assert!(
            error.to_string().contains("needs `[interrupts] harts`"),
            "{error}"
        );
    }

    #[test]
    fn a_per_line_rule_numbers_every_vector_entry_line() {
        {
            let id = "esp32s31";
            let placement = tracked(id).placement.expect("placement");
            let entries = placement
                .symbol
                .iter()
                .find(|rule| rule.name == "_runtime_isr_h0_l{n}")
                .expect("hart 0's entries");
            assert_eq!(entries.numbers, Some([1, 47]), "{id}");
            assert!(
                placement
                    .stack_swap
                    .iter()
                    .any(|rule| rule.numbers == Some([1, 47])),
                "{id}"
            );
        }
        let rule = |extra: &str| {
            format!(
                "{CHIP}[interrupts]\nlines = 4\n[placement]\nname = 'p'\n\
                 symbol = [{{ name = 'e{{n}}', bytes = 4, region = 'sram', presence = 'required', per-line = true{extra} }}]\n"
            )
        };
        let table: Table = toml::from_str(&rule("")).expect("valid TOML");
        let mut table = table;
        expand_rules(&mut table).expect("expands");
        assert_eq!(
            table["placement"]["symbol"][0]["numbers"],
            Value::Array(alloc::vec![Value::Integer(1), Value::Integer(3)])
        );
        let mut doubled: Table = toml::from_str(&rule(", numbers = [1, 2]")).expect("valid");
        assert!(expand_rules(&mut doubled).is_err());
        let mut no_lines: Table =
            toml::from_str(&rule("").replace("lines = 4\n", "")).expect("valid");
        assert!(expand_rules(&mut no_lines).is_err());
    }

    #[test]
    fn every_region_a_fact_names_is_one_the_memory_map_names() {
        let memory = |stacks: &str, rule_region: &str| {
            format!(
                "{CHIP}[memory]\ninternal-sram = {{ origin = 0x1000, length = 0x1000 }}\n\
                 flash-xip = {{ origin = 0x10000, length = 0x1000 }}\n\
                 stacks = '{stacks}'\n\
                 sections = {{ text = 'sram', rodata = 'sram', data = 'sram', bss = 'sram' }}\n\
                 [memory.attributes]\n\
                 sram = {{ access = 'rwx', kind = 'dma', cached = false }}\n\
                 flash-xip = {{ access = 'rx', kind = 'mapped', cached = true }}\n\
                 [placement]\nname = 'p'\n\
                 range = [{{ range = ['a', 'b'], region = '{rule_region}' }}]\n\
                 symbol = []\ninterrupt-handlers = []\nsection = []\nstack-swap = []\n"
            )
        };
        let read = facts(&memory("sram", "stacks")).expect("the stacks' region");
        assert_eq!(read.memory.expect("memory").stacks, RuntimeRegion::Sram);
        assert_eq!(
            read.placement.expect("placement").range[0].region,
            RegionName::Sram
        );
        // A misspelling, and a region the generator cannot place the task
        // stacks in, are refused where the facts are read.
        assert!(facts(&memory("sarm", "sram")).is_err());
        assert!(facts(&memory("retained", "sram")).is_err());
        assert!(facts(&memory("sram", "sarm")).is_err());
        // A region the chip does not map: this chip fits no PSRAM.
        let error = facts(&memory("sram", "psram")).expect_err("no PSRAM mapped");
        assert!(error.to_string().contains("`psram`"), "{error}");
        // The fact alone, without a placement, names a region the chip maps.
        let without_placement = |stacks: &str| {
            memory(stacks, "sram")
                .split("[placement]")
                .next()
                .map(String::from)
                .unwrap_or_default()
        };
        assert!(facts(&without_placement("sram")).is_ok());
        let error = facts(&without_placement("psram")).expect_err("no PSRAM mapped");
        assert!(error.to_string().contains("`stacks`"), "{error}");
        // The task stacks' fact and their rule are one fact.
        let error = facts(&memory("psram", "stacks")).expect_err("no PSRAM mapped");
        assert!(error.to_string().contains("`psram`"), "{error}");
        let s31 = tracked("esp32s31");
        let stacks = s31.memory.expect("memory").stacks;
        let rules: Vec<_> = s31
            .placement
            .expect("placement")
            .range
            .into_iter()
            .filter(|rule| rule.range[0].starts_with("__runtime_stack_hart"))
            .map(|rule| rule.region)
            .collect();
        assert_eq!(rules, [stacks.region(), stacks.region()]);
    }

    #[test]
    fn the_loader_lies_in_sram_and_the_retained_tail_in_the_retained_memory() {
        let s31 = tracked("esp32s31");
        let memory = s31.memory.clone().expect("memory");
        assert!(memory.validate(s31.boot_chain.as_ref(), None).is_ok());
        let mut chain = s31.boot_chain.clone().expect("boot chain");
        chain.second_stage_loader_start = memory.bootstrap_sram.end() + 4;
        assert!(memory.validate(Some(&chain), None).is_err());
        let mut chain = s31.boot_chain.clone().expect("boot chain");
        chain.retained_reserved_tail = 0x1_0000;
        assert!(memory.validate(Some(&chain), None).is_err());
        // The tail leaves the boot's stage word below it, or is refused.
        let mut chain = s31.boot_chain.clone().expect("boot chain");
        chain.retained_reserved_tail = memory.retained.expect("retained").length() - 4;
        assert!(memory.validate(Some(&chain), None).is_ok());
        chain.retained_reserved_tail += 1;
        assert!(memory.validate(Some(&chain), None).is_err());
    }

    #[test]
    fn the_boot_stage_word_is_the_last_word_below_the_retained_tail() {
        let s31 = tracked("esp32s31");
        assert_eq!(s31.boot_stage_word(), Some(0x2e00_7fe4));
        let mut without = s31.clone();
        without.boot_chain = None;
        assert_eq!(without.boot_stage_word(), None);
    }

    #[test]
    fn a_missing_key_is_refused_by_name() {
        let without_target = CHIP.replace("rust-target = 'riscv32imac-unknown-none-elf'\n", "");
        let error = facts(&without_target).expect_err("a required key is missing");
        assert!(error.to_string().contains("rust-target"), "{error}");
        assert!(error.to_string().starts_with("chip.toml: "), "{error}");
        let unknown =
            facts(&format!("{CHIP}colour = 'blue'\n")).expect_err("an unknown key is refused");
        assert!(unknown.to_string().contains("colour"), "{unknown}");
    }

    #[test]
    fn the_flash_and_the_psram_need_the_module() {
        let flash = format!(
            "{CHIP}[flash]\nbootloader = 0\npartition-table = 1\n\
             partitions = 'p.csv'\napplication-encoding = {{ mode = 'qio', frequency-mhz = 80 }}\n\
             bootloader-mode = 'dio'\nstart = 'reset'\n"
        );
        let error = facts(&flash.clone()).expect_err("no module");
        assert!(error.to_string().contains("`[module]`"), "{error}");
        let with_module = format!("{flash}[module]\nname = 'm'\nflash = {{ size-mib = 4 }}\n");
        let facts_with = facts(&with_module).expect("a module");
        assert_eq!(
            facts_with
                .flash
                .clone()
                .map(|flash| flash.application_encoding.size_mib),
            Some(4)
        );
        let flash_with = facts_with.flash.as_ref().expect("a flash map");
        assert_eq!(flash_with.partitions.application().name, "factory");
        assert_eq!(flash_with.partitions.otadata().offset, 0x9000);
        let small = format!("{flash}[module]\nname = 'm'\nflash = {{ size-mib = 1 }}\n");
        let error = facts(&small).expect_err("the table ends past 1 MiB");
        assert!(error.to_string().contains("past the module's"), "{error}");

        let memory = format!(
            "{CHIP}[memory]\ninternal-sram = {{ origin = 0, length = 16 }}\n\
             flash-xip = {{ origin = 16, length = 16 }}\npsram-origin = 64\nstacks = 'sram'\n\
             sections = {{ text = 'psram', rodata = 'psram', data = 'psram', bss = 'psram' }}\n\
             attributes = {{}}\n"
        );
        let error = facts(&memory).expect_err("no PSRAM fitted");
        assert!(error.to_string().contains("psram-origin"), "{error}");
    }

    #[test]
    fn the_rust_target_is_within_the_harts_isa() {
        assert!(facts(CHIP).is_ok());
        let wider = CHIP.replace("'rv32imac'", "'rv32imafc_zicsr_zifencei'");
        assert!(
            facts(&wider).is_ok(),
            "the harts may hold more than the target"
        );
        // The one parser reads versions and what `g` stands for.
        for isa in ["rv32i2p1_m2p0_a2p1_c2p0", "rv32gc"] {
            let read = CHIP.replace("'rv32imac'", &format!("'{isa}'"));
            assert!(facts(&read).is_ok(), "{isa}");
        }
        let smaller = CHIP.replace("riscv32imac-unknown", "riscv32imc-unknown");
        assert!(facts(&smaller).is_ok(), "a target may build for less");
        for (target, why) in [
            (
                "riscv32imafc-unknown-none-elf",
                "a target extension the harts lack",
            ),
            ("riscv32imac-unknown-linux-gnu", "not bare metal"),
            ("riscv64imac-unknown-none-elf", "not RV32"),
            ("riscv32mac-unknown-none-elf", "no base"),
            ("riscv32emac-unknown-none-elf", "another base"),
            (
                "riscv32imac_xfoo-unknown-none-elf",
                "a name the reader does not know",
            ),
            (
                "riscv32gc-unknown-none-elf",
                "what `g` stands for, beyond the harts",
            ),
        ] {
            let wrong = CHIP.replace("riscv32imac-unknown-none-elf", target);
            let error = facts(&wrong).expect_err(why);
            assert!(
                error.to_string().contains("within ISA `rv32imac`"),
                "{why}: {error}"
            );
        }
        for name in ["espv", "x", "xEspv", "x_espv"] {
            let wrong = CHIP.replace(
                "vendor-extensions = []",
                &format!("vendor-extensions = ['{name}']"),
            );
            let error = facts(&wrong).expect_err(name);
            assert!(
                error.to_string().contains("vendor extension"),
                "{name}: {error}"
            );
        }
        let named = CHIP.replace(
            "vendor-extensions = []",
            "vendor-extensions = ['xesploop', 'xespv']",
        );
        assert!(facts(&named).is_ok());
        for isa in [
            "rv64imac",
            "rv32mac",
            "rv32iMac",
            "rv32imac_",
            "rv32imac_z",
            "rv32imac_Zicsr",
            "rv32imam",
            "rv32i_zicsr_m",
        ] {
            let wrong = CHIP.replace("'rv32imac'", &format!("'{isa}'"));
            let error = facts(&wrong).expect_err(isa);
            assert!(error.to_string().contains("invalid ISA"), "{isa}: {error}");
        }
    }

    #[test]
    fn a_chip_has_at_most_one_board() {
        struct Boards(Vec<String>);
        impl Source for Boards {
            fn read(&mut self, path: &str) -> Result<String> {
                Err(format!("unread {path}").into())
            }
            fn files(&mut self, _: &str) -> Result<Vec<String>> {
                Ok(self.0.clone())
            }
        }
        let mut none = Boards(Vec::new());
        assert_eq!(
            top_layer(&mut none, "x").as_deref(),
            Ok("chips/x/facts/chip.toml")
        );
        let mut one = Boards(alloc::vec!["b.toml".into(), "README.md".into()]);
        assert_eq!(
            top_layer(&mut one, "x").as_deref(),
            Ok("chips/x/facts/boards/b.toml")
        );
        let mut two = Boards(alloc::vec!["b.toml".into(), "a.toml".into()]);
        let error = top_layer(&mut two, "x").expect_err("two boards");
        assert!(error.to_string().contains("a.toml, b.toml"), "{error}");
    }

    #[test]
    fn a_board_that_does_not_reach_the_chip_is_refused() {
        struct Stray;
        impl Source for Stray {
            fn read(&mut self, path: &str) -> Result<String> {
                match path {
                    "chips/x/facts/boards/b.toml" => Ok("schema = 2\n".into()),
                    _ => Err(format!("no {path}").into()),
                }
            }
            fn files(&mut self, _: &str) -> Result<Vec<String>> {
                Ok(alloc::vec!["b.toml".into()])
            }
        }
        let error = load(&mut Stray, "x").expect_err("the board extends nothing");
        assert!(
            error
                .to_string()
                .contains("does not extend chips/x/facts/chip.toml"),
            "{error}"
        );
    }
    #[test]
    fn redundant_core_count_must_agree_and_a_chip_states_no_guard() {
        let layers = crate::load(&mut crate::tracked::Tracked, "esp32s31").unwrap();
        let mut table = layers.table;
        for registry in crate::REGISTRY {
            table.remove(*registry);
        }
        let mut mismatch = table.clone();
        mismatch
            .get_mut("properties")
            .unwrap()
            .as_table_mut()
            .unwrap()
            .insert("cores".into(), Value::Integer(3));
        assert!(
            Facts::from_table(&mut tracked::Tracked, "esp32s31", "synthetic", mismatch)
                .unwrap_err()
                .to_string()
                .contains("disagrees")
        );
        table
            .get_mut("interrupts")
            .unwrap()
            .as_table_mut()
            .unwrap()
            .insert(
                "isr-stack-guard-bytes".into(),
                toml::toml! { 0 = 4096 }.into(),
            );
        assert!(
            Facts::from_table(&mut tracked::Tracked, "esp32s31", "synthetic", table)
                .unwrap_err()
                .to_string()
                .contains("the stack policy's")
        );
    }
}
