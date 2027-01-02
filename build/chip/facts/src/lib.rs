//! The facts of the Espressif chips, in one layered model.
//!
//! Each fact has one layer (README): the family
//! (`soc/espressif/family/facts/layers/family.toml`), the chip
//! (`soc/<vendor>/<id>/facts/chip.toml`), its ROM revision
//! (`soc/<vendor>/<id>/facts/rom-<revision>.toml`), the part, with what its
//! package holds (`soc/<vendor>/<id>/facts/parts/`), the module that carries the
//! part (`soc/<vendor>/<id>/facts/modules/`) and the board that carries the module
//! (`soc/<vendor>/<id>/facts/boards/`). What we decided stands beside them, in layers
//! of its own ([`decisions`]). A layer `extends` the layers below it
//! ([`resolve`]); [`load`] resolves a chip from its board and
//! [`Facts::from_table`] reads the result, derives what follows from it
//! (the PSRAM's size from the part, the flash's from the module,
//! `runtime-psram`, the rules of
//! each of the chip's harts) and checks it. Nothing here touches hardware or the
//! file system: a [`Source`] reads the files.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use oer_portable_machine_isa::{Isa, Xlen};
use serde::Deserialize;
use toml::{Table, Value};

mod isr_stack;
mod layers;
mod model;
mod pma;
pub mod roots;
pub mod sections;
pub mod stacks;
pub mod tracked;
mod vectors;

pub use isr_stack::{IsrStackAllocation, isr_stack_with_margin};
pub use layers::{Layers, Source, chain, resolve};
pub use model::*;
pub use pma::{FlashWindow, Pma, PmaEntry, PmaValue, PmaWindow, PmaWrite};
pub use vectors::Vectors;

/// The keys of a chip layer that hold the image registry, not facts
/// (`oer-build-chip-profile` reads them): a caller takes them out of the resolved
/// table before [`Facts::from_table`].
pub const REGISTRY: &[&str] = &["packages"];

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
/// chip layer, modules and boards.
pub fn platform_dir(id: &str) -> String {
    format!("soc/espressif/{id}/facts")
}

/// The chip layer of `id`, relative to the root.
pub fn chip_file(id: &str) -> String {
    format!("{}/chip.toml", platform_dir(id))
}

/// The stack policy of chip `id`, relative to the root.
pub fn stack_policy(id: &str) -> String {
    format!("soc/espressif/{id}/decisions/stack.toml")
}

/// What we decided of the boot of chip `id`, relative to the root.
pub fn boot_decisions(id: &str) -> String {
    format!("soc/espressif/{id}/decisions/layers/boot.toml")
}

/// The family's rows of sections and of the images' links.
pub const LINK_ROWS: &str = "soc/espressif/family/decisions/layers/link.toml";

/// The layers that hold what we decided, for every chip of the family and then
/// for chip `id`: each file of `decisions/layers`. They stand beside the facts,
/// so a key is a fact or a decision and never both.
pub fn decisions(source: &mut dyn Source, id: &str) -> Result<Vec<String>> {
    let mut found = Vec::new();
    for of in ["family", id] {
        let directory = format!("soc/espressif/{of}/decisions/layers");
        let mut files = source.files(&directory)?;
        files.retain(|name| name.ends_with(".toml"));
        files.sort();
        found.extend(files.iter().map(|name| format!("{directory}/{name}")));
    }
    Ok(found)
}

/// The files that the facts of chip `id` are read from, its decisions first,
/// from their `extends` alone: no key or override is checked.
pub fn files(source: &mut dyn Source, id: &str) -> Result<Vec<String>> {
    let mut files = decisions(source, id)?;
    let top = top_layer(source, id)?;
    files.extend(chain(source, &top)?);
    Ok(files)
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

/// The resolved layers of chip `id`, from its top layer down, with its
/// [`decisions`]; the chain includes the chip's own layer.
pub fn load(source: &mut dyn Source, id: &str) -> Result<Layers> {
    let top = top_layer(source, id)?;
    let decisions = decisions(source, id)?;
    let layers = resolve(source, &decisions, &top)?;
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
    /// Derived from [`Facts::isa`]: the hart's pointer; its word is
    /// [`Widths::WORD_BYTES`].
    pub widths: Widths,
    /// The non-standard extensions that every hart has beside [`Facts::isa`], by the
    /// names the vendor's toolchain gives them (`xesploop`): facts of the
    /// hart that no tool of ours decodes.
    pub vendor_extensions: Vec<String>,
    /// What a load or a store of a half or a word off its alignment does on every hart.
    pub misaligned_access: MisalignedAccess,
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
    /// The address map images are checked against; `None` for a chip whose
    /// images are not checked by address.
    pub memory: Option<Memory>,
    /// The parts of the address space beside that map, by name.
    pub windows: alloc::collections::BTreeMap<String, Window>,
    /// The interrupt contract the interrupt-stack check reads.
    pub interrupts: Option<InterruptContract>,
    /// The ROM the stack analyses read; `None` for a chip without a pinned
    /// ROM ELF.
    pub rom: Option<Rom>,
    /// The placement contract the placement check reads, with the rules of
    /// the chip's harts.
    pub placement: Option<Placement>,
    /// How code reaches a core other than core 0; a chip with more than one
    /// core names it.
    pub core_start: Option<CoreStart>,
    /// The core beside the harts; `None` for a chip without one.
    pub lp_core: Option<LpCore>,
    /// The family's PMA CSRs every hart's entry programs.
    pub pma: Option<PmaCsrs>,
    /// The PMA chain every hart's entry programs; a chip whose family has
    /// the PMA CSRs names it.
    pub pma_chain: Option<PmaChain>,
    /// The staged boot's host contract; a chip with images names it.
    pub staged: Option<StagedBoot>,
    /// Where a hart keeps the instructions of the accesses that the bus refused; `None` for a chip
    /// of which it is not known.
    pub refused_access: Option<RefusedAccess>,
    /// Where the host reads why the chip last reset; `None` for a chip whose
    /// stand cannot prove a power loss.
    pub reset_cause: Option<ResetCause>,
    /// Demangled function-name patterns the reachability report of every
    /// image watches.
    pub observed_functions: Vec<String>,
    /// The part of the chip.
    pub part: Option<Part>,
    /// The module that carries the part.
    pub module: Option<Module>,
    /// The board that carries the module.
    pub board: Option<Board>,
}

/// The widths of the hart's ISA: its word, the standard's, and its
/// pointer, derived from [`Facts::isa`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Widths {
    /// The pointer: XLEN, the base integer ISA's width.
    pub pointer_bytes: u32,
}

impl Widths {
    /// The ISA's word, 32 bits at any XLEN: what `lw` and `sw` move and the
    /// linker's `LONG` writes. The standard defines it, so no ISA string
    /// changes it.
    ///
    /// SOURCE: The RISC-V Instruction Set Manual, Volume I: Unprivileged
    /// ISA (version 20250508), chapter "Introduction": "a word (32 bits)".
    pub const WORD_BYTES: u32 = 4;

    /// The widths of the ISA named `isa`.
    pub fn of(isa: &str) -> Result<Self> {
        let xlen = Isa::parse(isa)
            .map_err(|_| format!("names invalid ISA `{isa}`"))?
            .xlen();
        Ok(Self {
            pointer_bytes: match xlen {
                Xlen::Rv32 => 4,
                Xlen::Rv64 => 8,
            },
        })
    }
}

/// What the harts do with a load or a store of a half or a word off its alignment, which the ISA
/// leaves to the chip.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum MisalignedAccess {
    /// It is not known to be made: code for the chip makes none. What a chip that states nothing
    /// has.
    #[default]
    Avoided,
    /// It is made in the memories, faster than by octets: a board showed both.
    Fast,
}

/// The facts as the layers state them, before what follows from them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Stated {
    id: String,
    family: String,
    isa: String,
    vendor_extensions: Vec<String>,
    #[serde(default)]
    misaligned_access: MisalignedAccess,
    rust_target: String,
    boot: Boot,
    espflash_chip: String,
    revisions: Vec<String>,
    properties: Properties,
    lp_fast_source: Option<LpFastSource>,
    memory: Option<StatedMemory>,
    #[serde(default)]
    windows: alloc::collections::BTreeMap<String, Window>,
    interrupts: Option<InterruptContract>,
    rom: Option<Rom>,
    placement: Option<Placement>,
    core_start: Option<CoreStart>,
    lp_core: Option<LpCore>,
    pma: Option<PmaCsrs>,
    pma_chain: Option<PmaChain>,
    staged: Option<StagedBoot>,
    sections: Option<Vec<sections::Section>>,
    link: Option<sections::Link>,
    refused_access: Option<RefusedAccess>,
    reset_cause: Option<ResetCause>,
    observed_functions: Vec<String>,
    part: Option<Part>,
    module: Option<Module>,
    board: Option<Board>,
}

/// The chip's `[memory]`: the part states the PSRAM's size.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct StatedMemory {
    internal_sram: Region,
    flash_xip: Region,
    psram_window: Option<Region>,
    retained: Option<Region>,
    stacks: RuntimeRegion,
    sections: StandardSections,
    attributes: alloc::collections::BTreeMap<RegionName, Attributes>,
}

/// The name of the `[windows]` row that holds the mask ROM's code.
pub const ROM_ROW: &str = "rom";

impl Facts {
    /// The mask ROM's code, which no image calls into: the `rom` row of
    /// `[windows]`; none for a chip without that row.
    pub fn rom_code(&self) -> Option<Region> {
        let window = self.windows.get(ROM_ROW)?;
        Region::new(window.start, window.end.checked_sub(window.start)?).ok()
    }

    /// The devices the chip's layers fit beside the SoC, the part's, the
    /// module's and the board's, in that order. The one reader of where a
    /// layer names a device; whoever needs a device's entry asks here.
    pub fn devices(&self) -> Vec<&LayerDevice> {
        let part = self.part.iter().flat_map(|part| part.devices.iter());
        let module = self.module.iter().flat_map(|module| module.devices.iter());
        let board = self.board.iter().flat_map(|board| board.devices.iter());
        part.chain(module).chain(board).collect()
    }

    /// The device the layers fit for `role`, if one does.
    pub fn device(&self, role: DeviceRole) -> Option<&LayerDevice> {
        self.devices()
            .into_iter()
            .find(|device| device.role == role)
    }

    /// The size in MiB of the memory the layers fit for `role`, if they fit
    /// one and state its size.
    pub fn memory_mib(&self, role: DeviceRole) -> Option<u32> {
        self.device(role).and_then(|device| device.size_mib)
    }

    /// The units of the devices the layers name, each its directory below
    /// the checkout (`ip/<vendor>/<unit>`).
    pub fn device_units(&self) -> Vec<&str> {
        self.devices()
            .into_iter()
            .map(|device| device.device.as_str())
            .collect()
    }

    /// The facts of chip `id` from its resolved `table` (whose top layer is
    /// `origin`, for messages): every fact key, and no other.
    pub fn from_table(id: &str, origin: &str, mut table: Table) -> Result<Self> {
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
        Self::derive(stated)
            .and_then(|facts| facts.check(id))
            .map_err(at)
    }

    fn derive(stated: Stated) -> Result<Self> {
        let part = stated.part;
        let layers = [
            part.iter()
                .flat_map(|part| part.devices.iter())
                .collect::<Vec<_>>(),
            stated
                .module
                .iter()
                .flat_map(|module| module.devices.iter())
                .collect(),
            stated
                .board
                .iter()
                .flat_map(|board| board.devices.iter())
                .collect(),
        ];
        let mut roles = alloc::collections::BTreeSet::new();
        let mut selects = alloc::collections::BTreeSet::new();
        for device in layers.iter().flatten() {
            if !roles.insert(device.role) {
                return Err(format!(
                    "the layers fit a second {:?} device: a device's layer names it once",
                    device.role
                )
                .into());
            }
            let Attach::CommandPort(attach) = &device.attach;
            if !selects.insert((attach.port.as_str(), attach.chip_select)) {
                return Err(format!(
                    "a second device at {}'s chip select {}",
                    attach.port,
                    u8::from(attach.chip_select)
                )
                .into());
            }
        }
        let psram_bytes = layers
            .iter()
            .flatten()
            .find(|device| device.role == DeviceRole::Psram)
            .map(|psram| {
                psram
                    .size_mib
                    .ok_or_else(|| Error::from("the PSRAM device states no `size-mib`"))?
                    .checked_mul(1 << 20)
                    .ok_or_else(|| Error::from("the PSRAM's size overflows u32"))
            })
            .transpose()?;
        let memory = stated
            .memory
            .map(|memory| {
                let psram = match (memory.psram_window, psram_bytes) {
                    (Some(window), Some(length)) => {
                        if length > window.length() {
                            return Err(format!(
                                "the part's {length:#x} bytes of PSRAM do not fit \
                                 `[memory] psram-window`'s {:#x}",
                                window.length()
                            )
                            .into());
                        }
                        Some(Region::new(window.origin(), length)?)
                    }
                    (None, None) => None,
                    (Some(_), None) => {
                        return Err(Error::from(
                            "`[memory] psram-window` maps a PSRAM the part does not hold",
                        ));
                    }
                    (None, Some(_)) => {
                        return Err(Error::from(
                            "the part holds PSRAM, and `[memory]` names no `psram-window`",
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
                Ok(Memory {
                    internal_sram: memory.internal_sram,
                    sram: memory.internal_sram,
                    flash_xip: memory.flash_xip,
                    psram_window: memory.psram_window,
                    psram,
                    runtime_psram,
                    retained: memory.retained,
                    stacks: memory.stacks,
                    sections: memory.sections,
                    attributes: memory.attributes,
                })
            })
            .transpose()?;
        let widths = Widths::of(&stated.isa)?;
        Ok(Self {
            id: stated.id,
            family: stated.family,
            widths,
            isa: stated.isa,
            vendor_extensions: stated.vendor_extensions,
            misaligned_access: stated.misaligned_access,
            rust_target: stated.rust_target,
            boot: stated.boot,
            espflash_chip: stated.espflash_chip,
            revisions: stated.revisions,
            properties: stated.properties,
            lp_fast_source: stated.lp_fast_source,
            memory,
            windows: stated.windows,
            interrupts: stated.interrupts,
            rom: stated.rom,
            placement: stated.placement,
            core_start: stated.core_start,
            lp_core: stated.lp_core,
            pma: stated.pma,
            pma_chain: stated.pma_chain,
            staged: match (stated.staged, &stated.sections) {
                (None, _) => None,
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
                        stage_two: staged.stage_two.derived(Widths::WORD_BYTES)?,
                        ..staged
                    })
                }
                (Some(_), None) => {
                    return Err("`[staged]` needs the family's `[[sections]]`".into());
                }
            },
            refused_access: stated.refused_access,
            reset_cause: stated.reset_cause,
            observed_functions: stated.observed_functions,
            part,
            module: stated.module,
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
            memory.validate(self.rom.as_ref())?;
        }
        if let Some(placement) = &self.placement {
            let memory = self
                .memory
                .as_ref()
                .ok_or("`[placement]` names regions of a `[memory]` map the chip lacks")?;
            placement.validate(memory)?;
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
        if self.rom.is_some() && self.rom_code().is_none() {
            return Err(format!(
                "`[rom]` names a mask ROM, and `[windows]` has no `{ROM_ROW}` row with its code"
            )
            .into());
        }
        if (self.properties.cores > 1) != self.core_start.is_some() {
            return Err(
                "`[core-start]` is named by exactly the chips with more than one core".into(),
            );
        }
        if let Some(core) = &self.lp_core {
            core.check(self.memory.as_ref())?;
        }
        if let Some(refused) = &self.refused_access {
            refused.check()?;
        }
        if self.pma.is_some() != self.pma_chain.is_some() {
            return Err(
                "`[pma-chain]` is named by exactly the chips whose family has `[pma]`".into(),
            );
        }
        if self.pma_chain.is_some() {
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
/// line, 1 to `[interrupts] lines` less one, a range rule's region
/// `stacks` is the region `[memory] stacks` names, and a range rule of a
/// `standard` section has the region `[memory] sections` names for it.
fn expand_rules(table: &mut Table) -> Result<()> {
    let stacks = table
        .get("memory")
        .and_then(|memory| memory.get(STACKS))
        .cloned();
    let standards = table
        .get("memory")
        .and_then(|memory| memory.get("sections"))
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
            if kind == "range"
                && let Some(standard) = fields
                    .get("standard")
                    .and_then(Value::as_str)
                    .map(String::from)
            {
                let region = standards
                    .as_ref()
                    .and_then(|sections| sections.get(&standard))
                    .cloned()
                    .ok_or_else(|| {
                        format!(
                            "a `[placement] range` rule of `{standard}` needs it in \
                             `[memory] sections`"
                        )
                    })?;
                if fields.insert("region".to_string(), region).is_some() {
                    return Err(format!(
                        "the `[placement] range` rule of `{standard}` has a region of its own"
                    )
                    .into());
                }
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
        Facts::from_table(id, layers.top(), table).expect("the tracked facts load")
    }

    fn facts(text: &str) -> Result<Facts> {
        let table: Table = toml::from_str(text).expect("valid TOML");
        Facts::from_table("chip-x", "chip.toml", table)
    }

    const CHIP: &str = "id = 'chip-x'\nobserved-functions = []\nfamily = 'f'\nisa = 'rv32imac'\n\
        vendor-extensions = []\nrust-target = 'riscv32imac-unknown-none-elf'\nboot = 'staged'\nespflash-chip = 'x'\n\
        revisions = []\n[properties]\nwifi-bands = []\nbluetooth = []\nieee802154 = false\n\
        cores = 1\n";

    #[test]
    fn a_misaligned_access_is_avoided_unless_the_chip_says_that_it_is_fast() {
        let of = |line: &str| {
            let stated = format!("misaligned-access = '{line}'\n{CHIP}");
            facts(&stated).map(|facts| facts.misaligned_access)
        };
        assert_eq!(
            facts(CHIP).unwrap().misaligned_access,
            MisalignedAccess::Avoided
        );
        assert_eq!(of("fast").unwrap(), MisalignedAccess::Fast);
        assert!(of("slow").is_err());
    }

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
        let error = Facts::from_table("esp32s31", "chip.toml", table.clone()).unwrap_err();
        assert!(error.to_string().contains("no bounded span"), "{error}");
        table.remove("placement");
        let error = Facts::from_table("esp32s31", "chip.toml", table).unwrap_err();
        assert!(error.to_string().contains("`[[sections]]`"), "{error}");
    }

    #[test]
    fn the_pma_chain_comes_with_the_family_s_pma_csrs_and_without_them_not() {
        let mut table = load(&mut tracked::Tracked, "esp32s31").unwrap().table;
        for registry in REGISTRY {
            table.remove(*registry);
        }
        let mut without_chain = table.clone();
        without_chain.remove("pma-chain");
        let error = Facts::from_table("esp32s31", "chip.toml", without_chain).unwrap_err();
        assert!(error.to_string().contains("`[pma-chain]`"), "{error}");
        let mut without_csrs = table;
        without_csrs.remove("pma");
        let error = Facts::from_table("esp32s31", "chip.toml", without_csrs).unwrap_err();
        assert!(error.to_string().contains("`[pma-chain]`"), "{error}");
    }

    #[test]
    fn the_registers_of_a_refused_access_are_each_another_and_their_bits_a_word_s() {
        let mut table = load(&mut tracked::Tracked, "esp32s31").unwrap().table;
        for registry in REGISTRY {
            table.remove(*registry);
        }
        let with = |key: &str, value: toml::Value| {
            let mut table = table.clone();
            let refused = table["refused-access"].as_table_mut().unwrap();
            refused.insert(key.into(), value);
            Facts::from_table("esp32s31", "chip.toml", table)
        };
        let number = |number: i64| toml::Value::Integer(number);
        for (key, value, said) in [
            ("bus-error", number(32), "a bit that a word has not"),
            ("held", number(32), "a bit that a word has not"),
            ("status", number(0xbe1), "a register twice"),
            (
                "stores",
                toml::Value::Array(vec![number(0xbe0)]),
                "a register twice",
            ),
        ] {
            let error = with(key, value).unwrap_err();
            assert!(error.to_string().contains(said), "{key}: {error}");
        }
        let facts = with("bus-error", number(31)).unwrap();
        assert_eq!(facts.refused_access.unwrap().bus_error, 31);
    }

    #[test]
    fn the_core_beside_the_harts_is_a_processor_of_its_own() {
        let chip = load(&mut tracked::Tracked, "esp32s31").unwrap();
        let mut table = chip.table;
        for registry in REGISTRY {
            table.remove(*registry);
        }
        let facts = Facts::from_table("esp32s31", "chip.toml", table.clone()).unwrap();
        let core = facts.lp_core.unwrap();
        // It is none of the harts, and its identity is hart 0's.
        assert_eq!(facts.properties.cores, 2);
        assert_eq!(core.mhartid, 0);
        let refused = |key: &str, value: toml::Value| {
            let mut table = table.clone();
            let core = table.get_mut("lp-core").unwrap().as_table_mut().unwrap();
            core.insert(key.into(), value);
            Facts::from_table("esp32s31", "chip.toml", table)
                .unwrap_err()
                .to_string()
        };
        assert!(refused("isa", "rv99".into()).contains("rv99"));
        for interrupts in [vec![3_i64, 3], vec![3, 32], vec![]] {
            let error = refused("interrupts", interrupts.into());
            assert!(error.contains("`[lp-core] interrupts`"), "{error}");
        }
        // It runs from a memory that the chip maps, whichever its facts name.
        let mut memory = facts.memory.unwrap();
        assert!(core.check(Some(&memory)).is_ok());
        memory.retained = None;
        memory.runtime_psram = None;
        memory.psram = None;
        for (name, said) in [
            (RegionName::Retained, "`retained`"),
            (RegionName::Psram, "`psram`"),
            (RegionName::RuntimePsram, "`runtime-psram`"),
        ] {
            let core = LpCore {
                memory: name,
                ..core.clone()
            };
            for memory in [Some(&memory), None] {
                let error = core.check(memory).unwrap_err().to_string();
                assert!(error.contains(said), "{error}");
            }
        }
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
        let error = Facts::from_table("esp32s31", "chip.toml", table).unwrap_err();
        assert!(error.to_string().contains("boot-hart"), "{error}");
    }

    #[test]
    fn the_tracked_chips_resolve_from_their_boards() {
        {
            let (id, board, module, part, revision) = (
                "esp32s31",
                "ESP32-S31-Function-CoreBoard-1",
                "ESP32-S31-WROOM-3-N16R16",
                "ESP32-S31NRV16",
                "rev0",
            );
            let layers = load(&mut tracked::Tracked, id).expect("the layers resolve");
            let decisions = decisions(&mut tracked::Tracked, id).expect("the decisions");
            assert_eq!(
                decisions.len(),
                5,
                "{id}: the family's three and the chip's two"
            );
            let (ours, facts) = layers.files.split_at(decisions.len());
            assert_eq!(ours, decisions);
            assert_eq!(
                facts.len(),
                6,
                "{id}: family, chip, ROM, part, module, board"
            );
            assert!(facts[3].contains("/parts/"), "{id}");
            assert!(facts[4].contains("/modules/"), "{id}");
            assert_eq!(
                facts[2],
                format!("soc/espressif/{id}/facts/rom-{revision}.toml")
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
            assert_eq!(
                facts.part.as_ref().map(|part| part.name.as_str()),
                Some(part)
            );
            assert_eq!(facts.family, "espressif");
            assert!(!facts.observed_functions.is_empty());
            assert_eq!(
                facts.rom.as_ref().map(|rom| rom.revision.as_str()),
                Some(revision)
            );
        }
    }

    /// The image owns the whole internal SRAM; the ROM keeps the stack that hart 1 waits on and
    /// its data at the top until stage two starts.
    #[test]
    fn the_image_owns_the_internal_sram_and_the_rom_keeps_hart_1_and_its_data_at_the_top() {
        {
            let (id, stack_of_hart_1, data) = ("esp32s31", 0x2f07_c600, 0x2f07_e600);
            let facts = tracked(id);
            let memory = facts.memory.as_ref().expect("memory");
            assert_eq!(memory.sram, memory.internal_sram, "{id}");
            let rom = facts.rom.as_ref().expect("rom");
            let running: Vec<_> = rom
                .sram
                .iter()
                .filter(|range| range.kept == Kept::Bootstrap)
                .collect();
            let [stack, last] = running[..] else {
                panic!("{id}: hart 1's stack and the ROM's data");
            };
            assert_eq!((stack.start, stack.end), (stack_of_hart_1, data), "{id}");
            assert_eq!(
                (last.start, last.end),
                (data, memory.internal_sram.end()),
                "{id}"
            );
        }
    }

    #[test]
    fn the_rom_s_sram_ranges_lie_in_the_internal_sram_in_order() {
        let s31 = tracked("esp32s31");
        let memory = s31.memory.clone().expect("memory");
        let rom = s31.rom.clone().expect("rom");
        assert!(memory.validate(Some(&rom)).is_ok());
        let mut outside = rom.clone();
        outside.sram[2].end = memory.internal_sram.end() + 4;
        assert!(memory.validate(Some(&outside)).is_err());
        let mut unordered = rom;
        unordered.sram.swap(0, 2);
        assert!(memory.validate(Some(&unordered)).is_err());
    }

    #[test]
    fn the_rom_s_saved_counters_are_words_of_what_it_keeps_until_stage_two() {
        let s31 = tracked("esp32s31");
        let memory = s31.memory.clone().expect("memory");
        let rom = s31.rom.clone().expect("rom");
        let kept = rom
            .sram
            .iter()
            .find(|range| range.kept == Kept::Bootstrap)
            .expect("the ROM's data")
            .start;
        let with = |origin, length| {
            let mut rom = rom.clone();
            rom.stood = Region::new(origin, length).ok();
            assert!(rom.stood.is_some());
            memory.validate(Some(&rom))
        };
        assert!(with(kept, 8).is_ok());
        for (origin, length) in [(kept - 4, 8), (kept + 2, 8), (kept, 6)] {
            let error = with(origin, length).expect_err("no words of the ROM's data");
            assert!(error.to_string().contains("`[rom] stood`"), "{error}");
        }
    }

    #[test]
    fn the_image_owns_the_whole_internal_sram_and_every_region_has_its_attributes() {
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
        let whole = facts(&base).expect("a memory map").memory.expect("memory");
        assert_eq!(
            whole.sram,
            Region::new(0x1000, 0x1000).expect("valid region")
        );
        assert_eq!(whole.sram, whole.internal_sram);
        let unattributed = base.replace("flash-xip = { access", "flash = { access");
        let error = facts(&unattributed).expect_err("an unmapped region's attributes");
        assert!(error.to_string().contains("memory.attributes"), "{error}");
    }

    #[test]
    fn the_rom_names_how_it_loads_the_first_image() {
        let boot = tracked("esp32s31").rom.expect("rom").boot;
        assert_eq!(
            boot,
            RomBoot {
                first_image: 0x2000,
                first_image_mode: FlashMode::Dio,
                header: ImageHeader::EspImage,
                start_after_write: Start::Reset,
            }
        );
    }

    /// The tracked chip's resolved table, without its registry.
    fn tracked_table(id: &str) -> Table {
        let mut table = load(&mut tracked::Tracked, id).unwrap().table;
        for registry in REGISTRY {
            table.remove(*registry);
        }
        table
    }

    #[test]
    fn the_rom_is_of_a_revision_the_chip_names() {
        let mut table = tracked_table("esp32s31");
        table["rom"]["revision"] = Value::String("rev9".into());
        let error =
            Facts::from_table("esp32s31", "chip.toml", table).expect_err("no such revision");
        assert!(error.to_string().contains("`rev9`"), "{error}");
    }

    #[test]
    fn a_mask_rom_without_its_address_map_row_is_refused() {
        let mut table = tracked_table("esp32s31");
        let windows = table["windows"].as_table_mut().expect("the windows");
        windows.remove(ROM_ROW).expect("the `rom` row");
        let error = Facts::from_table("esp32s31", "chip.toml", table).expect_err("no ROM row");
        assert!(error.to_string().contains("`rom` row"), "{error}");
    }

    #[test]
    fn the_rom_s_code_is_its_address_map_row() {
        let s31 = tracked("esp32s31");
        let row = s31.windows[ROM_ROW];
        let code = s31.rom_code().expect("the ROM's code");
        assert_eq!((code.origin(), code.end()), (row.start, row.end));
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
    fn the_part_sizes_the_psram_the_module_the_flash_and_the_probe_page_starts_the_runtime() {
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
        let psram = s31.device(DeviceRole::Psram).expect("the part's PSRAM");
        assert_eq!(
            (psram.size_mib, psram.device.as_str(), psram.attach.clone()),
            (
                Some(16),
                "ip/ap-memory/octal-psram",
                Attach::CommandPort(CommandPortAttach {
                    port: "MEMSPI3".to_owned(),
                    chip_select: ChipSelect::One,
                })
            )
        );
        let flash = s31.device(DeviceRole::Flash).expect("the module's flash");
        assert_eq!(
            (flash.size_mib, flash.device.as_str(), flash.attach.clone()),
            (
                Some(16),
                "ip/jedec/spi-nor",
                Attach::CommandPort(CommandPortAttach {
                    port: "SPI1".to_owned(),
                    chip_select: ChipSelect::Zero,
                })
            )
        );
        assert_eq!(
            s31.device_units(),
            ["ip/ap-memory/octal-psram", "ip/jedec/spi-nor"]
        );
        assert_eq!(
            s31.devices()
                .iter()
                .map(|device| device.role)
                .collect::<Vec<_>>(),
            [DeviceRole::Psram, DeviceRole::Flash]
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
                "_runtime_isr_unserved",
                "_runtime_isr_exit",
                "_runtime_mtvt",
                "__rustc::rust_begin_unwind",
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
        assert_eq!(s31.stack_swap.len(), 4);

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
    fn the_psram_window_needs_the_part_s_psram() {
        let memory = format!(
            "{CHIP}[memory]\ninternal-sram = {{ origin = 0, length = 16 }}\n\
             flash-xip = {{ origin = 16, length = 16 }}\npsram-window = {{ origin = 64, length = 16 }}\nstacks = 'sram'\n\
             sections = {{ text = 'psram', rodata = 'psram', data = 'psram', bss = 'psram' }}\n\
             attributes = {{}}\n"
        );
        let error = facts(&memory).expect_err("no PSRAM fitted");
        assert!(error.to_string().contains("psram-window"), "{error}");
    }

    /// A layer's device entry: `role`, the unit, a size and where it is
    /// wired.
    fn device(table: &str, role: &str, port: &str, select: u8) -> String {
        format!(
            "[[{table}.devices]]\nrole = '{role}'\ndevice = 'D'\nsize-mib = 2\n\
             attach = {{ port = '{port}', chip-select = {select} }}\n"
        )
    }

    #[test]
    fn a_device_s_role_is_named_by_one_layer_alone() {
        // The part fixes the PSRAM: a module naming it again is refused.
        let error = facts(&format!(
            "{CHIP}[part]\nname = 'p'\n{}[module]\nname = 'm'\n{}",
            device("part", "psram", "PORT", 1),
            device("module", "psram", "OTHER", 1)
        ))
        .expect_err("a second PSRAM");
        assert!(error.to_string().contains("second Psram"), "{error}");
    }

    #[test]
    fn a_device_names_its_unit() {
        let error = facts(&format!(
            "{CHIP}[part]\nname = 'p'\n{}",
            device("part", "psram", "PORT", 1).replace("device = 'D'\n", "")
        ))
        .expect_err("a device without its unit");
        assert!(error.to_string().contains("device"), "{error}");
    }

    #[test]
    fn a_port_s_chip_select_holds_one_device_and_a_port_may_hold_two() {
        let error = facts(&format!(
            "{CHIP}[part]\nname = 'p'\n{}[module]\nname = 'm'\n{}",
            device("part", "psram", "PORT", 1),
            device("module", "flash", "PORT", 1)
        ))
        .expect_err("two devices at one select");
        assert!(
            error
                .to_string()
                .contains("a second device at PORT's chip select 1"),
            "{error}"
        );
        let shared = facts(&format!(
            "{CHIP}[part]\nname = 'p'\n{}[module]\nname = 'm'\n{}",
            device("part", "psram", "PORT", 1),
            device("module", "flash", "PORT", 0)
        ))
        .expect("one port, two selects");
        assert_eq!(shared.devices().len(), 2);
    }

    #[test]
    fn a_device_is_wired_at_a_chip_select_its_port_has() {
        let error = facts(&format!(
            "{CHIP}[part]\nname = 'p'\n{}",
            device("part", "psram", "PORT", 2)
        ))
        .expect_err("a third chip select");
        assert!(error.to_string().contains("chip select 2"), "{error}");
        let error = facts(&format!(
            "{CHIP}[board]\nname = 'b'\n{}",
            device("board", "sensor", "PORT", 0)
        ))
        .expect_err("a role the chip does not use");
        assert!(error.to_string().contains("sensor"), "{error}");
    }

    #[test]
    fn the_psram_fits_its_window() {
        let memory = |window: &str| {
            format!(
                "{CHIP}[part]\nname = 'p'\n[[part.devices]]\nrole = 'psram'\n\
                 device = 'D'\nsize-mib = 2\nattach = {{ port = 'MEMSPI3', chip-select = 1 }}\n\
                 [module]\nname = 'm'\n\
                 [memory]\ninternal-sram = {{ origin = 0, length = 16 }}\n\
                 flash-xip = {{ origin = 16, length = 16 }}\npsram-window = {window}\nstacks = 'sram'\n\
                 sections = {{ text = 'psram', rodata = 'psram', data = 'psram', bss = 'psram' }}\n\
                 [memory.attributes]\n\
                 sram = {{ access = 'rwx', kind = 'dma', cached = false }}\n\
                 flash-xip = {{ access = 'rx', kind = 'mapped', cached = true }}\n\
                 psram = {{ access = 'rwx', kind = 'mapped', cached = true }}\n"
            )
        };
        let error = facts(&memory("{ origin = 0x100000, length = 0x100000 }"))
            .expect_err("2 MiB in a 1-MiB window");
        assert!(error.to_string().contains("psram-window"), "{error}");
        let fitted = facts(&memory("{ origin = 0x100000, length = 0x400000 }")).unwrap();
        let memory = fitted.memory.unwrap();
        assert_eq!(memory.psram, Some(Region::new(0x100000, 0x200000).unwrap()));
        assert_eq!(
            memory.psram_window,
            Some(Region::new(0x100000, 0x400000).unwrap())
        );
    }

    #[test]
    fn the_pointer_is_the_isa_s_xlen_and_the_word_is_32_bits() {
        assert_eq!(Widths::of("rv32imac").unwrap().pointer_bytes, 4);
        assert_eq!(Widths::of("rv64gc").unwrap().pointer_bytes, 8);
        assert!(Widths::of("rv33i").is_err());
        assert_eq!(Widths::WORD_BYTES, 4);
    }

    #[test]
    fn the_stage_two_offsets_follow_the_words_order() {
        let stated = StageTwo {
            magic: 1,
            abi_version: 2,
            words: HeaderWord::ALL.to_vec(),
            header_bytes: 0,
            magic_offset: 0,
            abi_version_offset: 0,
            header_size_offset: 0,
            crc_offset: 0,
        };
        let derived = stated.clone().derived(4).unwrap();
        assert_eq!(
            (
                derived.header_bytes,
                derived.magic_offset,
                derived.abi_version_offset,
                derived.header_size_offset,
                derived.crc_offset
            ),
            (48, 0, 4, 28, 44)
        );
        let mut moved = stated.clone();
        moved.words.rotate_left(1);
        let moved = moved.derived(4).unwrap();
        assert_eq!((moved.magic_offset, moved.crc_offset), (44, 40));
        // A word named twice, each other word still once, is refused.
        let mut twice = stated.clone();
        twice.words.push(HeaderWord::Magic);
        assert!(twice.derived(4).is_err());
        // A word missing is refused.
        let mut missing = stated;
        missing.words.pop();
        assert!(missing.derived(4).is_err());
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
            Ok("soc/espressif/x/facts/chip.toml")
        );
        let mut one = Boards(alloc::vec!["b.toml".into(), "README.md".into()]);
        assert_eq!(
            top_layer(&mut one, "x").as_deref(),
            Ok("soc/espressif/x/facts/boards/b.toml")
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
                    "soc/espressif/x/facts/boards/b.toml" => Ok("".into()),
                    _ => Err(format!("no {path}").into()),
                }
            }
            fn files(&mut self, directory: &str) -> Result<Vec<String>> {
                Ok(match directory {
                    "soc/espressif/x/facts/boards" => alloc::vec!["b.toml".into()],
                    _ => Vec::new(),
                })
            }
        }
        let error = load(&mut Stray, "x").expect_err("the board extends nothing");
        assert!(
            error
                .to_string()
                .contains("does not extend soc/espressif/x/facts/chip.toml"),
            "{error}"
        );
    }

    /// What we decided resolves beside the facts, the family's first, into one table; a key that
    /// a fact sets and a decision too is refused.
    #[test]
    fn a_key_is_a_fact_or_a_decision() {
        struct Tree(&'static str);
        impl Source for Tree {
            fn read(&mut self, path: &str) -> Result<String> {
                Ok(match path {
                    "soc/espressif/x/facts/chip.toml" => "[boot]\nmodes = 4\n".into(),
                    "soc/espressif/x/decisions/layers/a.toml" => self.0.into(),
                    "soc/espressif/family/decisions/layers/z.toml" => "ours = 1\n".into(),
                    other => return Err(format!("no {other}").into()),
                })
            }
            fn files(&mut self, directory: &str) -> Result<Vec<String>> {
                let names: &[&str] = match directory {
                    "soc/espressif/x/decisions/layers" => &["a.toml", "README.md"],
                    "soc/espressif/family/decisions/layers" => &["z.toml"],
                    _ => &[],
                };
                Ok(names.iter().map(ToString::to_string).collect())
            }
        }
        let mut tree = Tree("[boot]\nmode = 2\n");
        let layers = load(&mut tree, "x").expect("a table of both");
        assert_eq!(
            layers.files,
            [
                "soc/espressif/family/decisions/layers/z.toml",
                "soc/espressif/x/decisions/layers/a.toml",
                "soc/espressif/x/facts/chip.toml",
            ]
        );
        assert_eq!(files(&mut tree, "x").as_ref(), Ok(&layers.files));
        assert_eq!(layers.top(), "soc/espressif/x/facts/chip.toml");
        assert_eq!(layers.table["boot"]["modes"].as_integer(), Some(4));
        assert_eq!(layers.table["boot"]["mode"].as_integer(), Some(2));
        let error = load(&mut Tree("[boot]\nmodes = 2\n"), "x").expect_err("set by both");
        assert!(
            error.to_string().contains(
                "`boot.modes` is set by both soc/espressif/x/decisions/layers/a.toml and \
                 soc/espressif/x/facts/chip.toml"
            ),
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
            Facts::from_table("esp32s31", "synthetic", mismatch)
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
            Facts::from_table("esp32s31", "synthetic", table)
                .unwrap_err()
                .to_string()
                .contains("the stack policy's")
        );
    }
}
