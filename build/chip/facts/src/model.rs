//! The sections of the resolved facts, as every reader takes them.

use alloc::{collections::BTreeMap, format, string::String, vec::Vec};

use serde::{Deserialize, Serialize};

use crate::Result;

/// How an image starts an application.
///
/// Every chip's own images boot [`Boot::Staged`] (the family names no other);
/// [`Boot::EspIdfBootloader`] describes only an image the firmware catalog
/// builds with ESP-IDF (a vendor or peer image), whose own bootloader loads
/// its application.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Boot {
    /// The ESP-IDF second-stage bootloader loads the platform's bootstrap,
    /// which stages the runtime into PSRAM.
    Staged,
    /// The ESP-IDF second-stage bootloader loads an ESP-IDF application.
    EspIdfBootloader,
}

/// Supported LP-fast startup policy, independent of the register encoding.
/// RC_FAST requires a separate power/readiness policy and is not supported.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum LpFastSource {
    Xtal,
}

/// The `[core-start]` table: the functions that release a core other than
/// core 0 from reset or stall. An image that links one has a core running code
/// of its own, which its stack policy must then declare with a proven root;
/// an image that declares every other core unused links none.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CoreStart {
    /// Demangled function-name patterns, as the policy's `observed_functions`:
    /// `*` matches any substring, all other characters are literal.
    pub starters: Vec<String>,
    /// The functions of the cross-core call, same patterns. An image that
    /// links one runs code posted to another core, which no image does until
    /// the call is typed.
    pub ipc: Vec<String>,
}

/// The `[lp-core]` table: the core beside the harts, a processor of its own. No code of
/// ours is built for it; what the chip has of it is said here once.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LpCore {
    /// Its ISA, named as [`Facts::isa`](crate::Facts::isa).
    pub isa: String,
    /// The region of `[memory]` it runs from, which the harts share.
    pub memory: RegionName,
    /// The identities of its interrupts, ascending: each source has a fixed one.
    pub interrupts: Vec<u8>,
    /// What its `mhartid` reads. It may be a hart's too: the register tells a core
    /// only among the cores of its own environment.
    pub mhartid: u32,
}

impl LpCore {
    /// What the table states is one that a processor can have.
    ///
    /// # Errors
    /// An ISA that is none, a memory the chip does not name, or interrupts that do not
    /// ascend below 32.
    pub fn check(&self, memory: Option<&Memory>) -> Result<()> {
        crate::Widths::of(&self.isa)?;
        if memory
            .and_then(|memory| memory.region(self.memory))
            .is_none()
        {
            return Err(format!(
                "`[lp-core] memory` names `{}`, which `[memory]` does not map",
                self.memory
            )
            .into());
        }
        let ascend = self.interrupts.is_sorted_by(|one, next| one < next);
        if !ascend || self.interrupts.last().is_none_or(|last| *last >= 32) {
            return Err("`[lp-core] interrupts` ascend below 32".into());
        }
        Ok(())
    }
}

/// The `[pma]` table of the family: the vendor physical memory attribute
/// CSRs a secondary hart's generated entry programs and their encodings.
/// Vendor CSRs stay in the facts; `oer-portable-machine-riscv` holds only architectural ones.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct PmaCsrs {
    /// Entry n's configuration CSR is `cfg_csr + n`.
    pub cfg_csr: u16,
    /// Entry n's address CSR is `addr_csr + n`.
    pub addr_csr: u16,
    /// The number of entries.
    pub entries: u16,
    /// An address CSR holds the byte address shifted right by this.
    pub address_shift: u8,
    /// The bytes every bound is a multiple of: an address CSR keeps no lower bits.
    pub granule: u32,
    /// Configuration bits.
    pub enable: u32,
    pub execute: u32,
    pub write: u32,
    pub read: u32,
    /// The top-of-range address mode.
    pub top_of_range: u32,
    /// The region is not cached.
    pub noncacheable: u32,
    /// What a disabled entry reads: the value the entry writes before it
    /// programs the chain, and reads back.
    pub disabled: u32,
}

/// The `[refused-access]` table: the registers of the implementer's own in which a hart keeps the
/// instructions of the accesses that the bus refused.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct RefusedAccess {
    /// The register that says what refused the last access.
    pub status: u16,
    /// Its bit of the bus.
    pub bus_error: u8,
    /// The bit of a load's or a store's register that is up while it holds an instruction.
    pub held: u8,
    /// The loads' registers, the first refused first.
    pub loads: Vec<u16>,
    /// The stores', in the same order.
    pub stores: Vec<u16>,
}

impl RefusedAccess {
    /// Each bit is one of a word's, and each number another register's.
    pub(crate) fn check(&self) -> Result<()> {
        if u32::from(self.bus_error.max(self.held)) >= u32::BITS {
            return Err("`[refused-access]` names a bit that a word has not".into());
        }
        let mut numbers: Vec<u16> = self.registers().collect();
        numbers.sort_unstable();
        let named = numbers.len();
        numbers.dedup();
        if numbers.len() != named {
            return Err("`[refused-access]` names a register twice".into());
        }
        Ok(())
    }

    /// Every register of the table.
    pub fn registers(&self) -> impl Iterator<Item = u16> + '_ {
        let of_a_kind = self.loads.iter().chain(&self.stores);
        core::iter::once(self.status).chain(of_a_kind.copied())
    }
}

/// The access a PMA range grants.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PmaAccess {
    None,
    R,
    Rw,
    Rx,
    Rwx,
}

impl PmaAccess {
    /// Read, write and execute.
    pub const fn bits(self) -> (bool, bool, bool) {
        match self {
            Self::None => (false, false, false),
            Self::R => (true, false, false),
            Self::Rw => (true, true, false),
            Self::Rx => (true, false, true),
            Self::Rwx => (true, true, true),
        }
    }
}

/// One range of a secondary hart's PMA chain.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    untagged,
    expecting = "a PMA range names either a `region` or a `window` with its `access` and `cached`"
)]
pub enum PmaRange {
    Region(PmaRegion),
    Window(PmaGrant),
}

/// A PMA range of a `[memory]` region by name, with its bounds and
/// attributes.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct PmaRegion {
    pub name: String,
    pub region: MemoryPlace,
}

/// A place of the memory map another fact names (a PMA range, the
/// register model's RAM region): its bounds and attributes are the
/// memory map's ([`Memory::place`]).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum MemoryPlace {
    /// The chip's whole internal SRAM, the ROM's and the second-stage
    /// bootloader's reserves included, with the `sram` region's attributes.
    InternalSram,
    /// A region of the memory map.
    #[serde(untagged)]
    Mapped(RegionName),
}

impl MemoryPlace {
    /// The name as the facts write it.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InternalSram => "internal-sram",
            Self::Mapped(region) => region.as_str(),
        }
    }
}

impl core::fmt::Display for MemoryPlace {
    fn fmt(&self, out: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        out.write_str(self.as_str())
    }
}

/// A PMA range of a `[windows]` row by name, with what the hart is given there.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct PmaGrant {
    pub window: String,
    pub access: PmaAccess,
    pub cached: bool,
}

/// A `[windows]` row: a part of the address space beside the memory map's
/// regions, `end` exclusive.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Window {
    pub start: u32,
    pub end: u32,
}

impl PmaRange {
    /// The range's name.
    pub fn name(&self) -> &str {
        match self {
            Self::Region(range) => &range.name,
            Self::Window(range) => &range.window,
        }
    }
}

/// The `[pma-chain]` table: the PMA chain every hart's entry programs
/// before it leaves internal SRAM, the bootstrap's on the boot hart and the
/// generated entry on each secondary hart.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct PmaChain {
    /// The chain, in ascending, disjoint ranges.
    pub ranges: Vec<PmaRange>,
}

/// The `[reset-cause]` table: the field of the chip's register model
/// (`soc/<vendor>/<id>/registers/chip.toml`) that holds why the core last left
/// reset, which the stand reads through JTAG after a power cycle, and the
/// name of its power-on code among the field's values.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct ResetCause {
    /// `INSTANCE.REGISTER.FIELD` of the chip root.
    pub field: String,
    /// The name of the power-on reset's value of `field`.
    pub power_on: String,
}

/// A contiguous address range whose exclusive end fits the address space.
///
/// Fields cannot be constructed or mutated without checking the exclusive end.
/// ```compile_fail
/// use oer_build_chip_facts::Region;
/// let mut region = Region::new(1, 1).unwrap();
/// region.length = u32::MAX;
/// ```
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(try_from = "RegionFields", into = "RegionFields")]
pub struct Region {
    origin: u32,
    length: u32,
    end: u32,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RegionFields {
    origin: u32,
    length: u32,
}

/// A region's exclusive end cannot be represented as a u32 address.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RegionOverflow {
    pub origin: u32,
    pub length: u32,
}

impl core::fmt::Display for RegionOverflow {
    fn fmt(&self, out: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            out,
            "region at {:#010x} with length {:#x} ends past the address space",
            self.origin, self.length
        )
    }
}

impl core::error::Error for RegionOverflow {}

impl From<RegionOverflow> for crate::Error {
    fn from(error: RegionOverflow) -> Self {
        alloc::string::ToString::to_string(&error).into()
    }
}

impl TryFrom<RegionFields> for Region {
    type Error = RegionOverflow;

    fn try_from(fields: RegionFields) -> core::result::Result<Self, Self::Error> {
        Self::new(fields.origin, fields.length)
    }
}

impl From<Region> for RegionFields {
    fn from(region: Region) -> Self {
        Self {
            origin: region.origin,
            length: region.length,
        }
    }
}

impl Region {
    /// Admit a range only when its exclusive end fits u32, including empty ranges.
    pub const fn new(origin: u32, length: u32) -> core::result::Result<Self, RegionOverflow> {
        match origin.checked_add(length) {
            Some(end) => Ok(Self {
                origin,
                length,
                end,
            }),
            None => Err(RegionOverflow { origin, length }),
        }
    }

    /// The first address of the admitted range.
    pub const fn origin(self) -> u32 {
        self.origin
    }

    /// The admitted range length in bytes.
    pub const fn length(self) -> u32 {
        self.length
    }

    /// First address past the region, checked when the region was created.
    pub const fn end(self) -> u32 {
        self.end
    }

    /// Whether `start..end` is a (possibly empty) range inside this region.
    pub const fn contains_range(self, start: u64, end: u64) -> bool {
        start >= self.origin as u64 && end >= start && end <= self.end as u64
    }
}

/// What a region of the memory map is, as the chip layer states it for each
/// region it maps (`[memory.attributes]`); the checks read these, never a
/// region's name.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Attributes {
    pub access: RegionAccess,
    pub kind: RegionKind,
    /// Whether the L1 cache holds it.
    pub cached: bool,
}

/// What the CPU may do in a region of the memory map.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RegionAccess {
    /// It reads and fetches instructions.
    Rx,
    /// It reads, writes and fetches instructions.
    Rwx,
}

/// What a region of the memory map is.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RegionKind {
    /// It lies in the window the radio's DMA reaches (`SOC_DMA_LOW` to
    /// `SOC_DMA_HIGH`), and a reset entry initializes it.
    Dma,
    /// No reset entry initializes it: a record there survives a reset.
    Retained,
    /// Access goes through the MMU's mapping: code there cannot run while
    /// the cache is off.
    Mapped,
}

impl Attributes {
    /// Whether the L1 cache holds it.
    pub const fn cached(self) -> bool {
        self.cached
    }

    /// Whether an image's own code writes it.
    pub const fn writable(self) -> bool {
        matches!(self.access, RegionAccess::Rwx)
    }
}

/// A region of the memory map, by the name a fact gives it. A name the
/// facts misspell is refused where they are read; one the chip does not map
/// is refused there too ([`Memory::region`] answers `None` for it).
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RegionName {
    /// The whole internal SRAM the image owns.
    Sram,
    /// The memory no reset entry initializes.
    Retained,
    /// The flash's execute-in-place window.
    FlashXip,
    /// The PSRAM after the bootstrap's probe page, where a staged runtime is
    /// linked; it has the attributes of the `psram` it lies in.
    RuntimePsram,
    /// The part's whole PSRAM.
    Psram,
}

impl RegionName {
    /// The name as the facts write it.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sram => "sram",
            Self::Retained => "retained",
            Self::FlashXip => "flash-xip",
            Self::RuntimePsram => "runtime-psram",
            Self::Psram => "psram",
        }
    }

    /// The region whose `[memory.attributes]` entry this one has.
    const fn attributes_of(self) -> Self {
        match self {
            Self::RuntimePsram => Self::Psram,
            other => other,
        }
    }
}

impl core::fmt::Display for RegionName {
    fn fmt(&self, out: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        out.write_str(self.as_str())
    }
}

/// A region the runtime places its stacks or a standard section in: one of
/// the two its linker scripts name. Any other name is refused where the
/// facts are read.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeRegion {
    /// After the DMA memory in the internal SRAM, above the interrupt stacks.
    Sram,
    /// The runtime's part of PSRAM; the stacks lie after its payload,
    /// before its `.bss`.
    Psram,
}

impl RuntimeRegion {
    /// The region the placement check holds them to.
    pub const fn region(self) -> RegionName {
        match self {
            Self::Sram => RegionName::Sram,
            Self::Psram => RegionName::Psram,
        }
    }

    /// The region's name in the facts and in an image's manifest.
    pub const fn name(self) -> &'static str {
        self.region().as_str()
    }

    /// The region of that name.
    pub fn named(name: &str) -> Option<Self> {
        [Self::Sram, Self::Psram]
            .into_iter()
            .find(|region| region.name() == name)
    }

    /// The region's name in the runtime's linker scripts.
    pub const fn script(self) -> &'static str {
        match self {
            Self::Sram => "SRAM",
            Self::Psram => "PSRAM",
        }
    }
}

/// One of the runtime's four sections whose region is a choice.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum StandardSection {
    Text,
    Rodata,
    Data,
    Bss,
}

impl StandardSection {
    pub const ALL: [Self; 4] = [Self::Text, Self::Rodata, Self::Data, Self::Bss];

    /// Its name in the facts and in an image's manifest; its output section
    /// has a dot before it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Rodata => "rodata",
            Self::Data => "data",
            Self::Bss => "bss",
        }
    }
}

/// The region each of the runtime's standard sections lies in as the program
/// runs: a fact of the chip, as its stacks' region is, for an image that says
/// no other. No section is bound to a memory by its name: the rows of the
/// runtime's link and the placement's rules name the section and take its
/// region from here.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StandardSections {
    pub text: RuntimeRegion,
    pub rodata: RuntimeRegion,
    pub data: RuntimeRegion,
    pub bss: RuntimeRegion,
}

impl StandardSections {
    /// The region of `section`.
    pub const fn of(&self, section: StandardSection) -> RuntimeRegion {
        match section {
            StandardSection::Text => self.text,
            StandardSection::Rodata => self.rodata,
            StandardSection::Data => self.data,
            StandardSection::Bss => self.bss,
        }
    }

    /// These with the image's word in place of the chip's where `image` has one.
    #[must_use]
    pub fn with(self, image: impl Fn(StandardSection) -> Option<RuntimeRegion>) -> Self {
        let of = |section| image(section).unwrap_or_else(|| self.of(section));
        Self {
            text: of(StandardSection::Text),
            rodata: of(StandardSection::Rodata),
            data: of(StandardSection::Data),
            bss: of(StandardSection::Bss),
        }
    }
}

/// A region of the memory map with its name, as [`Memory::region`] names it,
/// and its attributes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MappedRegion {
    pub name: RegionName,
    pub region: Region,
    pub attributes: Attributes,
}

/// The address map host tools check images against and the chip's layout
/// crate (`soc/<vendor>/<id>/platform/layout`) generates its `LAYOUT` from.
///
/// The chip names its internal SRAM, its flash window, where PSRAM lies, its
/// retained memory and the attributes of each region; the part names the
/// PSRAM's size; `sram` is the whole internal SRAM, which the image owns;
/// `runtime_psram` is the PSRAM after the family's bootstrap probe page.
/// The part of the SRAM the bootstrap links in is not the chip's: the
/// second-stage bootloader keeps the rest (`oer-build-chip-boot-chain`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Memory {
    /// The chip's whole internal (HP) SRAM, the ROM's and the second-stage
    /// bootloader's reserves included.
    pub internal_sram: Region,
    /// The internal SRAM the image owns: all of it. The image calls no ROM
    /// function, so nothing the ROM keeps in SRAM outlives the bootstrap.
    pub sram: Region,
    pub flash_xip: Region,
    /// The cached external RAM aperture the MMU maps PSRAM into, on a chip
    /// that maps one apart from flash: the whole window, whatever the
    /// part holds.
    pub psram_window: Option<Region>,
    /// The part's PSRAM at the start of [`Self::psram_window`].
    pub psram: Option<Region>,
    /// Where a staged boot's runtime is linked.
    pub runtime_psram: Option<Region>,
    /// Memory no reset entry initializes (the chip's RTC fast or LP RAM),
    /// which keeps the panic record across a reset.
    pub retained: Option<Region>,
    /// The region the runtime's stacks lie in.
    pub stacks: RuntimeRegion,
    /// The region each of the runtime's standard sections lies in.
    pub sections: StandardSections,
    /// The attributes of every region the chip maps: `sram`, `flash-xip`
    /// and, where mapped, `psram` and `retained`. `runtime-psram` has the
    /// PSRAM's.
    pub attributes: BTreeMap<RegionName, Attributes>,
}

impl Memory {
    /// The region `name` names; `None` for one the chip does not map.
    pub fn region(&self, name: RegionName) -> Option<Region> {
        self.regions()
            .into_iter()
            .find(|mapped| mapped.name == name)
            .map(|mapped| mapped.region)
    }

    /// The bounds and attributes of `place`; `None` for a region the chip
    /// does not map or one without attributes.
    pub fn place(&self, place: MemoryPlace) -> Option<(Region, Attributes)> {
        match place {
            MemoryPlace::InternalSram => {
                Some((self.internal_sram, *self.attributes.get(&RegionName::Sram)?))
            }
            MemoryPlace::Mapped(name) => self
                .regions()
                .into_iter()
                .find(|mapped| mapped.name == name)
                .map(|mapped| (mapped.region, mapped.attributes)),
        }
    }

    /// Every region the chip maps with its attributes, the narrower first:
    /// `runtime-psram` before the `psram` it lies in.
    pub fn regions(&self) -> Vec<MappedRegion> {
        let named = [
            (RegionName::Sram, Some(self.sram)),
            (RegionName::Retained, self.retained),
            (RegionName::FlashXip, Some(self.flash_xip)),
            (RegionName::RuntimePsram, self.runtime_psram),
            (RegionName::Psram, self.psram),
        ];
        named
            .into_iter()
            .filter_map(|(name, region)| {
                Some(MappedRegion {
                    name,
                    region: region?,
                    attributes: *self.attributes.get(&name.attributes_of())?,
                })
            })
            .collect()
    }

    /// The region `start..end` lies wholly in, if any.
    pub fn region_of(&self, start: u64, end: u64) -> Option<MappedRegion> {
        self.regions()
            .into_iter()
            .find(|mapped| mapped.region.contains_range(start, end))
    }

    /// SRAM lies below PSRAM (the trap entries tell an interrupt stack from a
    /// task stack by address), every mapped region has its attributes, and
    /// the ROM's SRAM ranges lie in the internal SRAM in address order.
    pub(crate) fn validate(&self, rom: Option<&Rom>) -> Result<()> {
        let mut mapped: alloc::collections::BTreeSet<RegionName> =
            [RegionName::Sram, RegionName::FlashXip].into();
        if self.psram.is_some() {
            mapped.insert(RegionName::Psram);
        }
        if self.retained.is_some() {
            mapped.insert(RegionName::Retained);
        }
        let stated: alloc::collections::BTreeSet<RegionName> =
            self.attributes.keys().copied().collect();
        if stated != mapped {
            return Err(format!(
                "`[memory.attributes]` must name exactly the mapped regions {mapped:?}, \
                 and names {stated:?}"
            )
            .into());
        }
        if self
            .psram
            .is_some_and(|psram| self.sram.end() > psram.origin())
        {
            return Err("SRAM must lie below PSRAM".into());
        }
        let stacks = self.stacks.region();
        if self.region(stacks).is_none() {
            return Err(
                format!("`stacks` names region `{stacks}`, which the chip does not map").into(),
            );
        }
        let mut below = self.internal_sram.origin();
        for range in rom.map_or(&[][..], |rom| &rom.sram) {
            if range.start < below {
                return Err(format!(
                    "the ROM's SRAM ranges must be in address order without overlap: `{}` \
                     starts at {:#010x}",
                    range.name, range.start
                )
                .into());
            }
            below = range.end;
            if range.end <= range.start
                || !self
                    .internal_sram
                    .contains_range(u64::from(range.start), u64::from(range.end))
            {
                return Err(format!(
                    "the ROM's SRAM range `{}` {:#010x}..{:#010x} must lie in the internal SRAM",
                    range.name, range.start, range.end
                )
                .into());
            }
        }
        if let Some(rom) = rom
            && let Some(stood) = rom.stood
            && (!stood.origin().is_multiple_of(crate::Widths::WORD_BYTES)
                || !stood.length().is_multiple_of(crate::Widths::WORD_BYTES)
                || !rom.sram.iter().any(|range| {
                    range.kept == Kept::Bootstrap
                        && range.start <= stood.origin()
                        && stood.end() <= range.end
                }))
        {
            return Err(format!(
                "`[rom] stood` {:#010x}..{:#010x} is words of a range the ROM keeps until stage \
                 two starts",
                stood.origin(),
                stood.end()
            )
            .into());
        }
        Ok(())
    }

    /// The cached regions: code there cannot run while the cache is off.
    pub fn cached(&self) -> Vec<Region> {
        self.regions()
            .into_iter()
            .filter(|mapped| mapped.attributes.cached())
            .map(|mapped| mapped.region)
            .collect()
    }
}

/// The `[interrupts]` table: where an image's interrupt table, vectors and
/// dispatcher are, the levels every hart takes and the stack they run on.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct InterruptContract {
    pub table_symbol: String,
    pub table_entry_bytes: u32,
    /// Fields of a table entry as `[offset, bytes]`.
    pub table_source: [u32; 2],
    /// The CPU line the entry's source is routed to.
    pub table_line: [u32; 2],
    pub table_level: [u32; 2],
    /// The entry's handler class (`oer_soc_espressif_family_interrupt_table::Class`).
    pub table_class: [u32; 2],
    pub table_core: [u32; 2],
    pub table_handler: u32,
    /// The image's level tasks (`oer_soc_espressif_family_interrupt_table::TaskBinding`):
    /// a table of their own, with no source and no class.
    pub task_table_symbol: String,
    pub task_entry_bytes: u32,
    /// Fields of a level task as `[offset, bytes]`.
    pub task_line: [u32; 2],
    pub task_level: [u32; 2],
    pub task_core: [u32; 2],
    pub task_handler: u32,
    /// Every hart's hardware-vector table, one after another.
    pub vector_table_symbol: String,
    /// The words of one hart's table: the word of line `n` of hart `h` is
    /// word `h * vector_table_hart_slots + n`.
    pub vector_table_hart_slots: u32,
    /// The alignment of the vector table's base (`mtvt`): a power of two,
    /// at least 64 bytes, the hart's own beyond that.
    pub vector_table_alignment_bytes: u32,
    /// The alignment of the exception entry `mtvec` names in CLIC mode: a
    /// power of two, at least 64 bytes.
    pub mtvec_alignment_bytes: u32,
    pub exception_entry_symbol: String,
    /// The CPU lines of each hart's CLIC: `0..lines`, each with its word in
    /// the hart's vector table; line 0 is the exception entry's.
    pub lines: u32,
    /// The first line a peripheral source may be routed to; the lines below
    /// it are the core's own.
    pub first_source_line: u32,
    /// Implemented high bits of CLICINTCTL (CLICINTCTLBITS).
    pub control_bits: u8,
    /// MNLBITS selected by HAL; the number of levels follows from it.
    pub level_bits: u8,
    /// Arbitration order when level and priority are equal.
    pub tie_break: TieBreak,
    pub harts: Vec<u32>,
    /// The hart that owns reset and primary image initialization.
    pub boot_hart: u32,
    /// The debug triggers each hart has (breakpoints and watchpoints share
    /// them); the platform's runtime names the ones it arms.
    pub debug_triggers: u32,
    /// The most octets that one of them watches by an address with trailing ones, a power of two.
    pub debug_trigger_octets: u32,
    /// The exception entries that stand at once on a hart's interrupt stack: one where a
    /// second exception inside the handler locks the hart.
    pub exception_frames: u32,
    /// The interrupt stacks' guard bytes keyed by hart: not a fact of the
    /// chip but the stack policy's, which writes them into an image's
    /// profile (`StackPolicy::runtime_profile`), zero for each hart of an
    /// image that declines the guard. A chip file never states it.
    #[serde(skip)]
    pub isr_stack_guard_bytes: BTreeMap<u32, u32>,
}

/// CLIC arbitration after comparing level and priority.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TieBreak {
    /// The highest interrupt ID is selected first.
    HighestLine,
}

impl InterruptContract {
    /// The levels a line can hold: `1..=levels()`.
    pub fn levels(&self) -> Result<u32> {
        1u32.checked_shl(u32::from(self.level_bits))
            .ok_or_else(|| "CLIC level bits overflow the level count".into())
    }

    pub(crate) fn isr_stack_guard(&self, hart: u32) -> Result<u32> {
        self.isr_stack_guard_bytes
            .get(&hart)
            .copied()
            .ok_or_else(|| format!("no interrupt guard for hart {hart}").into())
    }

    /// The vector-entry lines of each hart: every line but line 0.
    pub fn vector_lines(&self) -> core::ops::Range<u32> {
        1..self.lines
    }

    /// Refuses a contract the generated vectors cannot stand on: its
    /// lines, levels, harts, guards and alignments.
    pub fn validate(&self) -> Result<()> {
        if self.lines < 2
            || self.lines > self.vector_table_hart_slots
            || !self.vector_table_hart_slots.is_power_of_two()
            || self.first_source_line == 0
            || self.first_source_line >= self.lines
        {
            return Err(
                "the CLIC's lines must fit the vector table, a power of two of words, \
                 and the source lines must lie above line 0 and below `lines`"
                    .into(),
            );
        }
        // SOURCE: RISC-V CLIC v0.9 (riscv-fast-interrupt, tag v0.9,
        // faa80cf6), `src/clic.adoc` "New xtvec CSR Mode for CLIC" and "New
        // xtvt CSRs": both bases lie on a 64-byte or greater power-of-two
        // boundary.
        if !self.vector_table_alignment_bytes.is_power_of_two()
            || self.vector_table_alignment_bytes < 64
            || !self.mtvec_alignment_bytes.is_power_of_two()
            || self.mtvec_alignment_bytes < 64
        {
            return Err(
                "the vector table's and mtvec's alignments are powers of two of at least 64 bytes"
                    .into(),
            );
        }
        if self.debug_triggers == 0 {
            return Err("a hart has at least one debug trigger".into());
        }
        if self.debug_trigger_octets < 4 || !self.debug_trigger_octets.is_power_of_two() {
            return Err("a debug trigger watches a power of two of at least four octets".into());
        }
        if self.exception_frames == 0 {
            return Err("an exception has at least one frame".into());
        }
        if self.control_bits > 8 || self.level_bits > self.control_bits {
            return Err("CLIC level bits must fit the implemented control bits (at most 8)".into());
        }
        let harts: alloc::collections::BTreeSet<_> = self.harts.iter().copied().collect();
        if !(0_u32..)
            .zip(&self.harts)
            .all(|(number, hart)| number == *hart)
            || !harts.contains(&self.boot_hart)
            || harts.len() != self.harts.len()
            || harts.is_empty()
        {
            return Err("the harts are 0 to n - 1 with the boot hart among them".into());
        }
        Ok(())
    }
}

/// The `[staged]` table: the staged boot's host contract.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct StagedBoot {
    /// The input sections the runtime's linker script places in regions the
    /// boot zeroes or refuses: `name` or `name.*`. Derived from
    /// `[[sections]]` ([`crate::sections::Layout::zeroed_inputs`]); no layer states it.
    #[serde(skip_deserializing)]
    pub zeroed_inputs: Vec<String>,
    /// The PSRAM page the bootstrap probes before it copies stage two; stage
    /// two lies after it.
    pub bootstrap_psram_bytes: u32,
    /// The page of the MMU that maps flash and PSRAM: stage two's payload
    /// fills at least one, and the bootstrap's text starts on one.
    pub mmu_page_bytes: u32,
    /// The ESP image's file and segment headers before the bootstrap's
    /// flash-mapped text in its first MMU page.
    pub image_segment_header_bytes: u32,
    /// The cold flash the bootstrap keeps for its flash timing tuning; zero
    /// on a chip whose bootstrap does not tune flash.
    pub flash_tuning_reference_bytes: u32,
    /// The page of the flash timing sweep: the reference span starts on one
    /// at its flash and its mapped address.
    pub flash_tuning_page_bytes: u32,
    /// The start of an image segment the second-stage loader loads.
    pub image_segment_alignment_bytes: u32,
    /// The stack pointer's alignment at every call (the psABI's): a stack's
    /// top lies on it.
    pub stack_alignment_bytes: u32,
    pub stage_two: StageTwo,
    pub bootstrap: BootstrapEntries,
}

/// The `[staged.bootstrap]` table: the bootstrap's entries, as its assembly
/// (soc/espressif/family/platform/bootstrap `entry.rs`) names them.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct BootstrapEntries {
    /// The ELF's entry point, which the second-stage bootloader enters.
    pub entry_symbol: String,
    /// The exception entry its reset entry installs in `mtvec`.
    pub exception_entry_symbol: String,
}

/// The stage-two image header the image pipeline packs: little-endian
/// words of the hart ([`crate::Widths::WORD_BYTES`]) in the order of
/// `words`. The offsets and the size follow from that order and the word;
/// no layer states them.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct StageTwo {
    pub magic: u32,
    pub abi_version: u32,
    /// The header's words in order, each once.
    pub words: Vec<HeaderWord>,
    /// Derived: the header's size, a word each of `words`.
    #[serde(skip_deserializing)]
    pub header_bytes: u32,
    /// Derived: where [`HeaderWord::Magic`] lies.
    #[serde(skip_deserializing)]
    pub magic_offset: u32,
    /// Derived: where [`HeaderWord::AbiVersion`] lies.
    #[serde(skip_deserializing)]
    pub abi_version_offset: u32,
    /// Derived: where [`HeaderWord::HeaderSize`] lies.
    #[serde(skip_deserializing)]
    pub header_size_offset: u32,
    /// Derived: where [`HeaderWord::PayloadCrc32`] lies; the payload CRC-32
    /// is computed with this field read as zero.
    #[serde(skip_deserializing)]
    pub crc_offset: u32,
}

/// A word of the stage-two header: what it holds.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum HeaderWord {
    /// The "STG2" magic, [`StageTwo::magic`].
    Magic,
    /// The bootstrap and runtime ABI version, [`StageTwo::abi_version`].
    AbiVersion,
    /// The PSRAM address the image is linked at.
    ImageStart,
    /// The entry, on the inherited stack.
    Entry,
    /// The initialized payload's end.
    PayloadEnd,
    /// The PSRAM BSS the bootstrap clears; the runtime clears it again.
    BssStart,
    /// The PSRAM BSS's end.
    BssEnd,
    /// The header's size, [`StageTwo::header_bytes`].
    HeaderSize,
    /// The executable range's start.
    TextStart,
    /// The executable range's end.
    TextEnd,
    /// A bit a hart with a task stack: the bootstrap opens its bus.
    UsedHarts,
    /// The payload CRC-32, which the host's packer writes.
    PayloadCrc32,
}

impl HeaderWord {
    /// Every word a header holds.
    pub const ALL: [Self; 12] = [
        Self::Magic,
        Self::AbiVersion,
        Self::ImageStart,
        Self::Entry,
        Self::PayloadEnd,
        Self::BssStart,
        Self::BssEnd,
        Self::HeaderSize,
        Self::TextStart,
        Self::TextEnd,
        Self::UsedHarts,
        Self::PayloadCrc32,
    ];
}

impl StageTwo {
    /// `self` with its offsets and size derived from `words` and the hart's
    /// word: word `n` lies at `n * word_bytes`. Refused unless `words`
    /// names every [`HeaderWord`] once.
    pub fn derived(self, word_bytes: u32) -> crate::Result<Self> {
        for word in HeaderWord::ALL {
            let count = self.words.iter().filter(|stated| **stated == word).count();
            if count != 1 {
                return Err(format!(
                    "`[staged.stage-two] words` names `{word:?}` {count} times, not once"
                )
                .into());
            }
        }
        let offset = |word: HeaderWord| -> crate::Result<u32> {
            self.words
                .iter()
                .position(|stated| *stated == word)
                .and_then(|index| u32::try_from(index).ok())
                .and_then(|index| index.checked_mul(word_bytes))
                .ok_or_else(|| "the stage-two header's offsets fit u32".into())
        };
        let header_bytes = u32::try_from(self.words.len())
            .ok()
            .and_then(|words| words.checked_mul(word_bytes))
            .ok_or("the stage-two header's size fits u32")?;
        Ok(Self {
            header_bytes,
            magic_offset: offset(HeaderWord::Magic)?,
            abi_version_offset: offset(HeaderWord::AbiVersion)?,
            header_size_offset: offset(HeaderWord::HeaderSize)?,
            crc_offset: offset(HeaderWord::PayloadCrc32)?,
            ..self
        })
    }
}

/// The `[rom]` table: the chip's mask ROM as the binary analyses read it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Rom {
    /// The chip revision whose mask ROM this is: one of the chip's
    /// `revisions`.
    pub revision: String,
    /// The id of the pinned ROM ELF in `soc/<vendor>/<id>/vendor/artifacts.toml`
    /// (`oer-vendor-pins`) the stack analyses run with.
    pub elf: String,
    /// What the ROM uses of the internal SRAM, `start..end`, and while it
    /// keeps each range.
    pub sram: Vec<RomSram>,
    /// Where it keeps the program counter each hart had at its last reset, a
    /// word a hart; `None` for a ROM that keeps none.
    pub stood: Option<Region>,
    /// The ROM as the first-stage loader.
    pub boot: RomBoot,
    /// How the ROM starts a secondary hart; `None` for a ROM of one hart.
    pub secondary: Option<RomSecondary>,
}

/// How the ROM starts a secondary hart (`[rom.secondary]`): read from the
/// ROM itself, not the SDK's statements about it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct RomSecondary {
    /// The bit of the boot word that sends the hart straight to the word's
    /// address with the bit cleared, past the ROM's `main` path; with the
    /// bit clear, the ROM's `main` path runs first.
    pub direct_jump_bit: u32,
}

/// The ROM as the first-stage loader (`[rom.boot]`): where it reads the
/// first image, in which read mode, the header it parses and how the chip
/// leaves its download mode after a write.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct RomBoot {
    /// The flash offset it reads the first image at.
    pub first_image: u32,
    /// The read mode it reads the first image in, which that image's header
    /// names.
    pub first_image_mode: FlashMode,
    /// The header it parses.
    pub header: ImageHeader,
    /// How the chip starts an image a writer wrote through its download
    /// mode.
    pub start_after_write: Start,
}

/// The header of an image the ROM loads.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ImageHeader {
    /// An ESP image: magic 0xe9, its segments and the chip id of its
    /// extended header.
    EspImage,
}

/// A range of internal SRAM the mask ROM uses.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct RomSram {
    pub name: String,
    pub start: u32,
    pub end: u32,
    pub kept: Kept,
}

/// While the ROM keeps a range of SRAM.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kept {
    /// Only in the ROM's UART, USB or SPI download mode, which never runs an
    /// image.
    Download,
    /// Until the boot chain hands the CPU to the image: the ROM's boot
    /// stacks, which the second-stage loader runs on.
    Boot,
    /// Until stage two starts: the ROM's `.data` and `.bss`, which the
    /// boot chain's ROM calls use. Stage two calls no ROM function and owns
    /// the whole internal SRAM.
    Bootstrap,
}

/// The `[placement]` table: where an image's linked symbols must lie in the
/// `[memory]` map. Regions are named as [`Memory::region`] names them.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Placement {
    /// The contract's name in the placement report.
    pub name: String,
    /// The flattened image: it spans these symbols from the origin of a
    /// region, and the flat file holds exactly them.
    pub image: Option<FlatImage>,
    /// The entry point and the `[start, end]` symbols of the text it lies in.
    pub entry: Option<Entry>,
    /// Symbol ranges that lie in a region, some of an exact size.
    pub range: Vec<RangeRule>,
    /// Symbols whose `bytes` from their address lie in a region.
    pub symbol: Vec<SymbolRule>,
    /// The regions every handler of the `[interrupts]` table lies in.
    pub interrupt_handlers: Vec<HandlerRegion>,
    /// Allocated sections, by name prefix, that lie in a region.
    pub section: Vec<SectionRule>,
    /// Entries whose first instruction swaps `sp` with `mscratch` before
    /// anything touches the interrupted stack.
    pub stack_swap: Vec<Symbols>,
}

/// A place an interrupt handler may lie in.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum HandlerRegion {
    /// The mask ROM's code, as the `[rom]` ELF holds it.
    Rom,
    /// A region of the memory map.
    #[serde(untagged)]
    Mapped(RegionName),
}

impl core::fmt::Display for HandlerRegion {
    fn fmt(&self, out: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Rom => out.write_str("rom"),
            Self::Mapped(name) => out.write_str(name.as_str()),
        }
    }
}

impl Placement {
    /// Every region the contract names is one `memory` maps.
    pub(crate) fn validate(&self, memory: &Memory) -> Result<()> {
        let named = self
            .image
            .iter()
            .map(|image| image.origin)
            .chain(self.range.iter().map(|rule| rule.region))
            .chain(self.symbol.iter().map(|rule| rule.region))
            .chain(self.section.iter().map(|rule| rule.region))
            .chain(
                self.interrupt_handlers
                    .iter()
                    .filter_map(|place| match place {
                        HandlerRegion::Rom => None,
                        HandlerRegion::Mapped(name) => Some(*name),
                    }),
            );
        for name in named {
            if memory.region(name).is_none() {
                return Err(format!(
                    "`[placement]` names region `{name}`, which the chip's `[memory]` does not map"
                )
                .into());
            }
        }
        Ok(())
    }
}

/// The flattened image's span.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct FlatImage {
    pub start: String,
    pub end: String,
    /// The region whose origin the image starts at.
    pub origin: RegionName,
}

/// The entry point and its text.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Entry {
    pub symbol: String,
    /// The bounds of the code it lies in.
    pub text: [String; 2],
    /// The bounds of the code it lies in where it copies the ordinary code itself.
    pub beside_copied_text: Option<[String; 2]>,
}

impl Entry {
    /// The bounds of the code it lies in, of an image whose ordinary code runs in
    /// `text` and is loaded in `loaded`.
    pub fn text_of<R: PartialEq>(&self, text: R, loaded: R) -> &[String; 2] {
        match &self.beside_copied_text {
            Some(beside) if text != loaded => beside,
            Some(_) | None => &self.text,
        }
    }
}

/// `[start, end]` symbols that lie in `region`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct RangeRule {
    pub range: [String; 2],
    pub region: RegionName,
    /// The hart a per-hart rule stands for; `None` for an image-wide one.
    pub hart: Option<u32>,
    /// The section the range is of, whose region is the image's word or the
    /// chip's (`[memory] sections`); `None` for a range whose region is the
    /// rule's own.
    pub standard: Option<StandardSection>,
    /// The range's exact size, where the chip's stack policy or the image
    /// gives one: no facts file states it. A range sized at link time has
    /// none, and its region limits it.
    #[serde(skip_deserializing)]
    pub bytes: Option<u64>,
}

/// Symbols whose `bytes` from their address lie in `region`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct SymbolRule {
    /// A symbol, or with `numbers` a family as [`Symbols`] names it.
    pub name: String,
    pub numbers: Option<[u32; 2]>,
    pub bytes: u64,
    pub region: RegionName,
    pub presence: Presence,
    /// The hart a per-hart rule stands for; `None` for an image-wide one.
    pub hart: Option<u32>,
}

/// Whether an image may lack a symbol.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Presence {
    Required,
    Optional,
}

/// Allocated sections whose name starts with `prefix`, each wholly in
/// `region`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct SectionRule {
    pub prefix: String,
    pub region: RegionName,
}

impl SymbolRule {
    /// The symbols the rule holds.
    pub fn symbols(&self) -> Symbols {
        Symbols {
            name: self.name.clone(),
            numbers: self.numbers,
            hart: self.hart,
        }
    }
}

/// One symbol, or a numbered family: `name` with `{n}` replaced by each of
/// `numbers` (inclusive).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Symbols {
    pub name: String,
    pub numbers: Option<[u32; 2]>,
    /// The hart a per-hart family stands for; `None` for an image-wide one.
    pub hart: Option<u32>,
}

impl Symbols {
    /// Every symbol named.
    pub fn names(&self) -> Vec<String> {
        match self.numbers {
            None => alloc::vec![self.name.clone()],
            Some([first, last]) => (first..=last)
                .map(|number| self.name.replace("{n}", &format!("{number}")))
                .collect(),
        }
    }
}

/// A Wi-Fi band the chip's radio serves.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub enum WifiBand {
    #[serde(rename = "2g4")]
    Band2g4,
    #[serde(rename = "5g")]
    Band5g,
}

/// A Bluetooth mode the chip's controller serves.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum BluetoothMode {
    Le,
    BrEdr,
}

/// The `[properties]` table of a chip.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Properties {
    pub wifi_bands: Vec<WifiBand>,
    pub bluetooth: Vec<BluetoothMode>,
    pub ieee802154: bool,
    pub cores: u8,
}

/// An SPI flash read mode of an ESP image header.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum FlashMode {
    Qio,
    Qout,
    Dio,
    Dout,
}

/// How the stand starts an image it wrote into a board's flash.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Start {
    /// The writer's hard reset after the last segment starts the image.
    Reset,
    /// The writer leaves the ROM in its download mode; a power-on reset of
    /// the board's hub port starts the image, or an RTS reset on a board
    /// that does not reset by power: on such a chip an RTS reset out of
    /// download mode starts the image with its USB Serial/JTAG console
    /// silent, and the writer's own reset can leave it in download mode.
    PowerOn,
}

/// The `[part]` table: the part of the chip, its ordering code, with the
/// devices its package holds beside the SoC.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Part {
    pub name: String,
    /// The devices the package holds (the PSRAM die); none for a part
    /// without one.
    #[serde(default)]
    pub devices: Vec<LayerDevice>,
}

/// The `[module]` table: the module that carries the part, with the
/// devices it fits (its flash) and its antenna.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Module {
    pub name: String,
    #[serde(default)]
    pub devices: Vec<LayerDevice>,
    /// The antenna its radio's power limits count with; none for a module
    /// whose facts name no gain.
    #[serde(default)]
    pub antenna: Option<Antenna>,
}

/// The `[module.antenna]` table: the antenna the module is used with.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Antenna {
    /// Its gain over an isotropic antenna, in hundredths of a dBi.
    pub gain_mbi: i32,
}

/// The `[board]` table: the board that carries the module, with the
/// devices it fits beside it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Board {
    pub name: String,
    #[serde(default)]
    pub devices: Vec<LayerDevice>,
}

/// A device a layer fits beside the SoC, in one form at the part, the
/// module and the board: the layer that fixes the device's presence names
/// it, and no later layer names its role again.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct LayerDevice {
    /// What the chip uses the device as.
    pub role: DeviceRole,
    /// The device's unit: its directory below the checkout
    /// (`ip/<vendor>/<unit>`), whose facts the register model reads by this
    /// path and refuses when they do not load.
    pub device: String,
    /// A memory's size in MiB; `None` for a device that is no memory.
    pub size_mib: Option<u32>,
    /// The voltages the device runs at; `None` where nothing of ours sets its supply.
    pub supply_mv: Option<SupplyRange>,
    /// Where the composition wires the device.
    pub attach: Attach,
}

/// The voltages a device runs at, both ends its own, in millivolts.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct SupplyRange {
    pub least: u32,
    pub most: u32,
}

/// What the chip uses a device beside it as.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeviceRole {
    /// The memory the PSRAM controller maps.
    Psram,
    /// The memory the flash controller maps, which the image is read from.
    Flash,
}

/// A device's transport and its address on it: an enum of transports, of
/// which the command port is the one the chip's facts hold today.
///
/// Read as the command port's form while it is the one transport, so a
/// refusal names its field; a second transport makes it a tagged enum.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(from = "CommandPortAttach", into = "CommandPortAttach")]
pub enum Attach {
    CommandPort(CommandPortAttach),
}

impl From<CommandPortAttach> for Attach {
    fn from(attach: CommandPortAttach) -> Self {
        Self::CommandPort(attach)
    }
}

impl From<Attach> for CommandPortAttach {
    fn from(attach: Attach) -> Self {
        match attach {
            Attach::CommandPort(attach) => attach,
        }
    }
}

/// A device on a memory controller's command port.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct CommandPortAttach {
    /// The controller's instance as the chip's register model names it
    /// (`MEMSPI3`), which the register model checks is a command port.
    /// Two devices may share a port at its two chip selects.
    pub port: String,
    /// The chip select the device is wired to.
    pub chip_select: ChipSelect,
}

/// One of a memory controller's two chip selects.
///
/// SOURCE: ip/espressif/spi1-mem-s/facts/type.toml (`MISC`'s
/// `CS0_DIS`, `CS1_DIS`) and that of `spi1-mem-c` (`SPI_MEM_CS0_DIS`,
/// `SPI_MEM_CS1_DIS`): the command ports' two chip-select lines.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(try_from = "u8", into = "u8")]
pub enum ChipSelect {
    Zero,
    One,
}

impl TryFrom<u8> for ChipSelect {
    type Error = String;

    fn try_from(line: u8) -> core::result::Result<Self, String> {
        match line {
            0 => Ok(Self::Zero),
            1 => Ok(Self::One),
            line => Err(format!("chip select {line}: a command port has 0 and 1")),
        }
    }
}

impl From<ChipSelect> for u8 {
    fn from(line: ChipSelect) -> Self {
        match line {
            ChipSelect::Zero => 0,
            ChipSelect::One => 1,
        }
    }
}

#[cfg(test)]
mod region_tests {
    use super::*;

    #[test]
    fn region_admission_checks_the_exclusive_end_and_retains_inputs() {
        assert_eq!(
            Region::new(u32::MAX, 1),
            Err(RegionOverflow {
                origin: u32::MAX,
                length: 1
            })
        );
        assert_eq!(
            Region::new(1, u32::MAX),
            Err(RegionOverflow {
                origin: 1,
                length: u32::MAX
            })
        );
        for (origin, length) in [(0, 0), (u32::MAX, 0), (0, u32::MAX), (u32::MAX - 1, 1)] {
            let region = Region::new(origin, length).unwrap();
            assert_eq!((region.origin(), region.length()), (origin, length));
            assert_eq!(
                u64::from(region.end()),
                u64::from(origin) + u64::from(length)
            );
            assert!(region.contains_range(u64::from(origin), u64::from(region.end())));
            assert!(!region.contains_range(u64::from(origin), u64::from(region.end()) + 1));
        }
    }

    #[test]
    fn deserialization_cannot_bypass_region_admission_or_supply_a_cached_end() {
        let error = toml::from_str::<Region>("origin = 4294967295\nlength = 1").unwrap_err();
        assert!(alloc::string::ToString::to_string(&error).contains("ends past the address space"));
        assert!(toml::from_str::<Region>("origin = 0\nlength = 1\nend = 0").is_err());
        let region = Region::new(0x100, 0x200).unwrap();
        let value = toml::Value::try_from(region).unwrap();
        assert!(value.get("end").is_none());
        assert_eq!(value.try_into::<Region>().unwrap(), region);
    }
}
