//! The chip root as written.

use std::{collections::BTreeMap, path::PathBuf};

use oer_build_registers_shape::mmio::{Dim, Sourced};
use serde::Deserialize;

use super::joined::{Block, Feed, Joined};

/// The chip root: includes, instances, interrupts, the analog-I2C space,
/// the devices behind command ports, RAM regions and the placement of
/// memory layouts.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct RootFile {
    pub chip: String,
    /// The chip's shared dictionaries and flag sets, relative to the root.
    #[serde(default)]
    pub definitions: Option<String>,
    pub types: Vec<String>,
    /// The units the chip has instances of: each its directory below the
    /// checkout (`ip/<vendor>/<unit>`), whose own facts hold its type.
    #[serde(default)]
    pub units: Vec<String>,
    #[serde(default)]
    pub layouts: Vec<String>,
    /// The files that hold the instances, relative to the root; a root that names
    /// them has none of its own.
    #[serde(default)]
    pub instance_files: Vec<String>,
    #[serde(default)]
    pub instances: Vec<Instance>,
    /// The buses, by their addresses. A root that names them states the whole tree: every
    /// instance then says its clocks, its resets and its power domain, or why not.
    #[serde(default)]
    pub buses: Vec<Bus>,
    #[serde(default)]
    pub power_domains: Vec<PowerDomain>,
    #[serde(default)]
    pub dma_requests: Vec<DmaRequest>,
    /// The maps of the gates that a sleep leaves open.
    #[serde(default)]
    pub sleep_maps: Vec<SleepMap>,
    #[serde(default)]
    pub interrupts: Vec<Interrupt>,
    pub interrupt_sources: InterruptSources,
    #[serde(default)]
    pub unbound_interrupts: Vec<UnboundInterrupt>,
    #[serde(default)]
    pub shared_controls: Vec<SharedControl>,
    #[serde(default)]
    pub gate_groups: Vec<GateGroup>,
    #[serde(default)]
    pub unbound_controls: Vec<UnboundControl>,
    #[serde(default)]
    pub clock_sources: Vec<ClockSource>,
    #[serde(default)]
    pub analog_i2c: AnalogSpace,
    #[serde(default)]
    pub command_port: CommandPortSpace,
    #[serde(default)]
    pub ram_regions: Vec<RamRegionRow>,
    #[serde(default)]
    pub layout_placements: Vec<LayoutPlacement>,
}

/// A file of the root's instances.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct InstanceFile {
    pub instances: Vec<Instance>,
}

/// One MMIO instance of a type.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Instance {
    /// The file that holds the row.
    #[serde(skip)]
    pub file: PathBuf,
    #[serde(default)]
    pub dim: Option<Dim>,
    pub name: String,
    /// Its type, or why none describes its registers.
    #[serde(rename = "type")]
    pub block: Block,
    pub base: u64,
    pub extent: Extent,
    pub sources: Vec<String>,
    #[serde(default)]
    pub clocks: Joined<Control>,
    /// The clocks its unit asks for that no bit of the chip shuts.
    #[serde(default)]
    pub ungated: Vec<Ungated>,
    #[serde(default)]
    pub resets: Joined<Control>,
    #[serde(default)]
    pub muxes: Vec<Mux>,
    /// The power of its memories: a bit of another instance that takes it off as one.
    #[serde(default)]
    pub powers: Joined<Control>,
    /// The power domains it lies in.
    #[serde(default)]
    pub power_domains: Joined<Membership>,
    /// What its registers stand on that no one bit switches.
    #[serde(default)]
    pub conditions: Vec<Condition>,
    /// Each hart reaches its own copy of the instance's words at the same
    /// address.
    #[serde(default)]
    pub hart_local: Option<Sourced>,
}

impl Instance {
    /// The selectors before the clock `role`.
    pub fn muxes_of(&self, role: &str) -> impl Iterator<Item = &Mux> {
        self.muxes
            .iter()
            .filter(move |mux| super::stands_before(&mux.role, role))
    }
}

/// A fixed gate or reset link to an expanded MMIO field identity.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Control {
    pub role: String,
    pub field: String,
    pub sources: Vec<String>,
    /// The instance's registers are this control's, by these sources: a clock keeps them behind its gate, a
    /// reset puts them at their reset values, and a power has them in what it feeds.
    #[serde(default)]
    pub registers: Option<RegistersBehind>,
    /// Of a clock without a mux: the clock source that the gate lets through.
    #[serde(default)]
    pub feed: Option<Feed>,
}

/// A bus of the chip: the addresses that are reached through it.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Bus {
    pub name: String,
    pub ranges: Vec<AddressRange>,
    pub sources: Vec<String>,
}

/// The addresses from `from` on and before `to`.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddressRange {
    pub from: u64,
    pub to: u64,
}

/// A part of the chip whose power goes as one.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct PowerDomain {
    pub name: String,
    /// The field that takes it off in a sleep, a bit for each of its banks, where it can go off.
    #[serde(default)]
    pub off_in_sleep: Option<String>,
    /// The domains that are off before this one may be.
    #[serde(default)]
    pub after: Vec<String>,
    pub sources: Vec<String>,
}

/// What a DMA controller's channel is bound to by a number.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct DmaRequest {
    pub controller: String,
    pub number: u16,
    /// The one way in which the number means this, where it means another in the other way.
    #[serde(default)]
    pub direction: Option<Direction>,
    pub instance: String,
    /// What of the instance asks, where more than one does.
    #[serde(default)]
    pub part: Option<String>,
    /// Why the number may be another.
    #[serde(default)]
    pub doubt: Option<String>,
    pub sources: Vec<String>,
}

/// The way of a DMA channel, as the controller sees it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "kebab-case")]
pub enum Direction {
    /// From the peripheral into the memory.
    In,
    /// Out of the memory to the peripheral.
    Out,
}

/// A map of the power unit's with a bit for each gate that it holds open in a sleep.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct SleepMap {
    pub name: String,
    /// The fields that hold the map, its lowest bits first.
    pub fields: Vec<String>,
    pub gates: Vec<SleepGate>,
    pub sources: Vec<String>,
}

/// A bit of a sleep's map. Every bit of a map has a row from 0 on.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct SleepGate {
    pub bit: u8,
    pub name: String,
    /// Whose clock it is, or what was searched.
    pub of: Joined<String>,
    /// Why the number may be another.
    #[serde(default)]
    pub doubt: Option<String>,
}

/// An instance's place in a power domain.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Membership {
    pub name: String,
    pub sources: Vec<String>,
}

/// A clock of an instance that no bit shuts, so that no owner has a gate to open before the block runs. A mux may select it.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Ungated {
    pub role: String,
    pub sources: Vec<String>,
}

/// The registers of an instance that a shut gate or a power that is off keeps from the CPU, so that a store
/// into them is lost or a load has no answer, or that a held reset line does and puts at their reset values. An
/// instance without one says nothing of what a gate, a power or a line does to them.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct RegistersBehind {
    /// Of a clock and of a power: the byte offset from which on they lie behind it, where that is not the whole instance.
    #[serde(default)]
    pub from: u32,
    pub sources: Vec<String>,
}

/// What a board showed the registers of an instance to stand on, where no source says one bit of it: a name for the proof
/// that it is there, and nothing that a write switches.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Condition {
    pub role: String,
    /// The byte offset before which its registers lie, where that is not the whole instance.
    #[serde(default)]
    pub before: Option<u32>,
    pub sources: Vec<String>,
}

/// A selector and its sourced input encodings. Unlisted encodings are unknown.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Mux {
    pub role: String,
    pub field: String,
    pub inputs: BTreeMap<String, String>,
    pub sources: Vec<String>,
}

/// One field shared by exactly these distinct MMIO instances.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct SharedControl {
    pub name: String,
    pub field: String,
    pub instances: Vec<String>,
    pub sources: Vec<String>,
}

/// A vendor's fixed group of gate bits, independent of its consumers.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct GateGroup {
    pub name: String,
    pub fields: Vec<String>,
    pub sources: Vec<String>,
}

/// A gate or a reset that no instance binds, with the reason.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct UnboundControl {
    pub field: String,
    pub reason: String,
    pub sources: Vec<String>,
}

/// A clock-tree source; only known facts are stated.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct ClockSource {
    pub name: String,
    #[serde(default)]
    pub frequency_hz: Option<u64>,
    #[serde(default)]
    pub parent: Option<String>,
    /// What selects it, where it has no one parent.
    #[serde(default)]
    pub selector: Option<Selector>,
    /// The one bit that opens the source, `INSTANCE.REGISTER.FIELD`.
    #[serde(default)]
    pub gate: Option<String>,
    /// The field that divides the parent, by its code and one.
    #[serde(default)]
    pub divider: Option<String>,
    pub sources: Vec<String>,
}

/// The field that selects a clock source and its inputs by their codes. Unlisted codes are
/// unknown.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Selector {
    pub field: String,
    pub inputs: BTreeMap<String, String>,
}

/// All interrupt numbers are in `0..count`, each bound or explicitly unbound.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct InterruptSources {
    pub count: u32,
    pub sources: Vec<String>,
}

/// A source whose hardware owner or output is not established.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct UnboundInterrupt {
    pub source: u16,
    pub name: String,
    pub reason: String,
    pub sources: Vec<String>,
}

/// The size of an instance's window; a `partial` one is the part the
/// sources show, with its own sources.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Extent {
    pub size: u64,
    #[serde(default)]
    pub partial: bool,
    #[serde(default)]
    pub sources: Vec<String>,
}

/// One interrupt source of the chip, bound to an instance.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Interrupt {
    pub name: String,
    pub source: u16,
    pub instance: String,
    #[serde(default)]
    pub output: Option<String>,
    pub sources: Vec<String>,
}

/// The analog-I2C address space.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct AnalogSpace {
    /// Where the master's word of a read's selection has the first slave's bit; a root
    /// whose routes name a slave's bit states it.
    pub read_select_shift: Option<u8>,
    #[serde(default)]
    pub instances: Vec<AnalogInstance>,
}

/// One analog-I2C block, addressed by its code.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct AnalogInstance {
    pub name: String,
    #[serde(rename = "type")]
    pub block_type: String,
    pub code: u8,
    pub sources: Vec<String>,
    #[serde(default)]
    pub routes: Vec<crate::analog::Route>,
}

/// The devices reached through a memory controller's command port.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct CommandPortSpace {
    #[serde(default)]
    pub instances: Vec<CommandPortInstance>,
}

/// A memory controller whose user transactions reach the devices the
/// facts attach to it (`attach.port`).
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct CommandPortInstance {
    pub name: String,
    /// The MMIO instance whose user transactions reach the devices.
    pub port: String,
    pub sources: Vec<String>,
}

/// A RAM region memory layouts are placed in, as the root writes it: a
/// place of the chip facts' memory map by its name (`memory`), whose
/// bounds are the facts', or a region stated by its bounds in a `view`,
/// with its `sources`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct RamRegionRow {
    pub name: String,
    #[serde(default)]
    pub memory: Option<oer_build_chip_facts::MemoryPlace>,
    #[serde(default)]
    pub view: Option<AddressView>,
    #[serde(default)]
    pub base: Option<u64>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub sources: Vec<String>,
}

/// Whose address a stated region's base is.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum AddressView {
    /// The CPU's: an address of its memory map.
    Cpu,
    /// A bus master's own, the instance named (`{ bus = "WIFI_MAC" }`): the
    /// same memory may lie elsewhere in the CPU's map, or nowhere in it.
    Bus(String),
}

/// A RAM region memory layouts are placed in, resolved: its bounds and
/// where they come from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RamRegion {
    pub name: String,
    pub base: u64,
    pub size: u64,
    pub origin: RegionOrigin,
}

/// Where a RAM region's bounds come from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RegionOrigin {
    /// The chip facts' place of this name, in the CPU's view.
    Facts(oer_build_chip_facts::MemoryPlace),
    /// The root's own statement, in its view, with its sources.
    Stated {
        view: AddressView,
        sources: Vec<String>,
    },
}

/// The RAM regions one memory layout lies in.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct LayoutPlacement {
    pub layout: String,
    pub regions: Vec<String>,
}
