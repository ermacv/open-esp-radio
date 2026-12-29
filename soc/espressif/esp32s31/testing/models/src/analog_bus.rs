//! The analog I2C bus as device models for the journal of register
//! accesses, in two levels of one contract's shape, and the bus's view of
//! the journal's record.
//!
//! - [`AnalogMaster`], the transport: two hosts, each publishing a command
//!   at a write of its control word and answering the word's reads, busy as
//!   its script says, with a read command's byte in the data field. It
//!   answers MMIO words ([`Answers`]) and names no analog register's
//!   behaviour.
//! - An [`AnalogSpace`], the devices behind the bus: told of each byte a
//!   write command leaves at its [`Address`], it answers a byte for each
//!   read command. Each device keeps its own state; [`AnalogAsWritten`] is
//!   the register file alone.
//! - [`bus_view`], the bus's level of a record: a pure function of the
//!   journal's entries.
//!
//! The master reads a command through the PAC's host placement over a copy
//! of the word, never by a mask.

use alloc::{collections::BTreeMap, vec::Vec};
use core::cell::Cell;

use oer_portable_machine_model::{
    Access, Answers, BlockWords, Direction, Entry, EntryIndex, Read, Region, RunInstant, Width,
    Write, offset,
};
use oer_portable_values_address_space::Offset;
use oer_portable_values_bounded::bits::U32;
/// A [`Command`]'s direction, the PAC's name, for the readers of the
/// bus's view.
pub use oer_soc_espressif_esp32s31_pac::i2c_ana_mst::dictionaries::ReadWrite;
use oer_soc_espressif_esp32s31_pac::{
    analog_i2c::{self, Address, Host},
    i2c_ana_mst::{I2cAnaMst, ana_conf1, i2c0_ctrl, i2c1_ctrl},
    instances,
};

use oer_portable_time_values::Duration;

use crate::regions::i2c_ana_mst::REGION as I2C_ANA_MST;
use oer_portable_machine_model::host_idle::HostIdle;

/// The words of the master a copy holds: its block's window.
const WORDS: usize = instances::i2c_ana_mst::SIZE / 4;

/// The devices behind the bus, as the master meets them: a write command
/// leaves a byte at an address, a read command is answered a byte, each at
/// the run's time `now` of the command (the journal's time), which the
/// master passes on.
pub trait AnalogSpace {
    /// A write command left `byte` at `address` at `now`.
    fn written(&self, address: Address, byte: u8, now: RunInstant);

    /// The byte a read command of `address` finds at `now`.
    fn answer(&self, address: Address, now: RunInstant) -> u8;
}

/// The analog registers as a register file alone: each reads the byte its
/// last write left, and before the first write the fill.
pub struct AnalogAsWritten {
    fill: u8,
    sensor: u8,
    bytes: Cell<BTreeMap<Address, u8>>,
}

impl core::fmt::Debug for AnalogAsWritten {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("AnalogAsWritten")
            .field("fill", &self.fill)
            .finish_non_exhaustive()
    }
}

impl AnalogAsWritten {
    /// Every register unwritten, reading `fill`.
    pub const fn new(fill: u8) -> Self {
        Self {
            fill,
            sensor: fill,
            bytes: Cell::new(BTreeMap::new()),
        }
    }

    /// Every register unwritten, reading zero, but the temperature sensor's
    /// range, which reads what the reset of its analog side leaves: the
    /// range of DAC 15 and the bit above it.
    /// SOURCE: HW_S31_TSENS_RANGE_BEHIND_POWER_ON_20261225.
    pub const fn behind_the_sensor_s_power_on() -> Self {
        Self::with_the_sensor_at(0x2f)
    }

    /// Every register unwritten, reading zero, but the temperature sensor's
    /// range, which reads `byte`: a sensor that an earlier reading left in
    /// another range.
    pub const fn with_the_sensor_at(byte: u8) -> Self {
        Self {
            fill: 0,
            sensor: byte,
            bytes: Cell::new(BTreeMap::new()),
        }
    }

    /// The byte the last write left at `address`; none before the first.
    pub fn byte(&self, address: Address) -> Option<u8> {
        let bytes = self.bytes.take();
        let byte = bytes.get(&address).copied();
        self.bytes.set(bytes);
        byte
    }

    /// Every register written, with the byte its last write left: the
    /// register file's state.
    pub fn written_bytes(&self) -> Vec<(Address, u8)> {
        let bytes = self.bytes.take();
        let written = bytes
            .iter()
            .map(|(&address, &byte)| (address, byte))
            .collect();
        self.bytes.set(bytes);
        written
    }
}

impl AnalogSpace for AnalogAsWritten {
    fn written(&self, address: Address, byte: u8, _: RunInstant) {
        let mut bytes = self.bytes.take();
        bytes.insert(address, byte);
        self.bytes.set(bytes);
    }

    fn answer(&self, address: Address, _: RunInstant) -> u8 {
        self.byte(address).unwrap_or_else(|| {
            if address == analog_i2c::saradc::i2c_saradc_tsens_dac::I2C_SARADC_TSENS_DAC.address() {
                self.sensor
            } else {
                self.fill
            }
        })
    }
}

/// What `write` of the master's leaves in `block`: as written, but for the
/// high byte of `ANA_CONF1`, which is a status and holds nothing written.
///
/// SOURCE: HW15_S31_I2C_20261027, HW_S31_SDM_HOLDS_THE_CHANNEL_20261226: the
/// byte reads 0 behind a store of 0xff.
fn left(block: &mut BlockWords<'_>, write: &Write) {
    use ana_conf1::{ANA_CONF1_MASK, OFFSET};
    if write.region == I2C_ANA_MST && write.offset.get() / 4 == offset!(OFFSET).get() / 4 {
        block.put(write.offset, !ANA_CONF1_MASK, 0);
    }
}

/// When a host reads busy (made up for a test: the device gives no figure
/// of its own).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostScript {
    /// Idle as [`HostIdle`] says of each host, by the run's time: a command
    /// is a write of its control word.
    Idle(HostIdle),
    /// Idle for the commands of either host before this one, counted from
    /// 0, and busy from it on.
    StuckFrom(usize),
    /// Idle but for `busy` after each of `commands`, counted from 0 over
    /// both hosts: completions that run out, each host idle again after
    /// them. The ordinal names the transaction's command whose completion
    /// runs out.
    BusyAfter {
        commands: &'static [usize],
        busy: Duration,
    },
    /// Each host idle as its own [`HostIdle`] says, host 0's first.
    PerHost([HostIdle; 2]),
}

/// One host's state.
#[derive(Clone, Copy, Debug, Default)]
struct HostState {
    /// The run's time of its last command; none before the first.
    command_at: Option<RunInstant>,
    /// The byte the space answered its last command, a read; none after a
    /// write command.
    read: Option<u8>,
}

/// The analog I2C master, the transport: two hosts, each publishing a
/// command at a write of its control word, over the devices of `S`.
///
/// - A write of a host's control word publishes a command: a write tells
///   the space of its byte, a read asks the space for one.
/// - A read of the word answers its busy bit as the script says; idle after
///   a read command, the word's data field holds the space's byte.
///
/// The instant of the latch is a rule of this model: the master takes a
/// command, its register and a write's byte, at the write of the control
/// word, and the space is told of the write or asked for the read's byte
/// there, once. The device fixes a read's byte somewhere inside its busy
/// window, which no record observes; the model's instant gives the same
/// byte because no other path reaches the register while its host is busy
/// (a block is served by one host, and the code under test waits for the
/// host's idle before its next command).
///
/// SOURCE: ROM_REV0_PHY_I2C (`phy_chip_i2c_readReg_org` at 0x2f829ffa, the
/// command and its busy poll and data; `phy_chip_i2c_writeReg` at
/// 0x2f82a30e), BX12_S31_I2C_HOST_PUBLICATION_20261027
/// (`soc/espressif/esp32s31/registers/evidence/bx-irq-123-131.toml`).
#[derive(Debug)]
pub struct AnalogMaster<S> {
    script: HostScript,
    space: S,
    hosts: Cell<[HostState; 2]>,
    /// The commands published, over both hosts.
    commands: Cell<usize>,
    /// The resets of a host.
    resets: Cell<usize>,
    /// Whether the last read of a host's control word found it busy; none
    /// before the first.
    busy_at_last_read: Cell<Option<bool>>,
}

impl AnalogMaster<AnalogAsWritten> {
    /// A master whose hosts read idle at once over registers that read as
    /// written, zero before: the model of a run that does not script the
    /// bus.
    pub const fn idle() -> Self {
        Self::new(
            HostScript::Idle(HostIdle::AtFirstRead),
            AnalogAsWritten::behind_the_sensor_s_power_on(),
        )
    }
}

impl<S: AnalogSpace> AnalogMaster<S> {
    /// The master with no command published, its hosts as `script` says,
    /// over `space`.
    pub const fn new(script: HostScript, space: S) -> Self {
        Self {
            script,
            space,
            hosts: Cell::new(
                [HostState {
                    command_at: None,
                    read: None,
                }; 2],
            ),
            commands: Cell::new(0),
            resets: Cell::new(0),
            busy_at_last_read: Cell::new(None),
        }
    }

    /// The devices behind the bus.
    pub fn space(&self) -> &S {
        &self.space
    }

    /// The commands published so far, over both hosts.
    pub fn commands(&self) -> usize {
        self.commands.get()
    }

    /// The resets of a host so far, over both.
    pub fn resets(&self) -> usize {
        self.resets.get()
    }

    /// Whether the last read of a host's control word found it busy; none
    /// before the first.
    pub fn busy_at_last_read(&self) -> Option<bool> {
        self.busy_at_last_read.get()
    }

    /// Told of `write`: a write of a host's control word publishes its
    /// command. One of the start-or-reset bit alone is the host's own reset and no command: nothing
    /// is asked of a register, and the host is busy as after a command.
    ///
    /// SOURCE: ROM_REV0_PHY_I2C (`phy_i2c_master_reset` stores that bit alone and spins on the busy
    /// bit behind it). How long it is busy the script makes up.
    pub fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        left(block, write);
        let Some(host) = host_of(write.region, write.offset) else {
            return;
        };
        if is_reset(write.word, host) {
            self.resets.set(self.resets.get().saturating_add(1));
            self.update(host, |state| {
                state.command_at = Some(write.now);
                state.read = None;
            });
            return;
        }
        self.commands.set(self.commands.get().saturating_add(1));
        let read = match command(write.word, host) {
            Some((ReadWrite::Write, address, byte)) => {
                self.space.written(address, byte, write.now);
                None
            }
            Some((ReadWrite::Read, address, _)) => Some(self.space.answer(address, write.now)),
            None => None,
        };
        self.update(host, |state| {
            state.command_at = Some(write.now);
            state.read = read;
        });
    }

    /// `read` comes: a host's control word holds the command
    /// as written, busy as the script says, and idle after a read command
    /// the space's byte in its data field.
    pub fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        let Some(host) = host_of(read.region, read.offset) else {
            return;
        };
        let state = self.state(host);
        let idle = match self.script {
            HostScript::Idle(idle) => idle.idle(read.now, state.command_at),
            HostScript::PerHost([zero, one]) => match host {
                Host::Host0 => zero,
                Host::Host1 => one,
            }
            .idle(read.now, state.command_at),
            HostScript::StuckFrom(command) => self.commands.get() <= command,
            HostScript::BusyAfter { commands, busy } => {
                let published = self.commands.get();
                !commands
                    .iter()
                    .any(|&command| published == command.saturating_add(1))
                    || HostIdle::AfterEachCommand(busy).idle(read.now, state.command_at)
            }
        };
        self.busy_at_last_read.set(Some(!idle));
        let Some((direction, address, data)) = command(read.word, host) else {
            return;
        };
        let data = match (idle, state.read) {
            (true, Some(byte)) => byte,
            _ => data,
        };
        let word = word(host, direction, address, data);
        block.set(read.offset, if idle { word } else { with_busy(host, word) });
    }

    fn state(&self, host: Host) -> HostState {
        let hosts = self.hosts.get();
        match host {
            Host::Host0 => hosts[0],
            Host::Host1 => hosts[1],
        }
    }

    fn update(&self, host: Host, change: impl FnOnce(&mut HostState)) {
        let mut hosts = self.hosts.get();
        match host {
            Host::Host0 => change(&mut hosts[0]),
            Host::Host1 => change(&mut hosts[1]),
        }
        self.hosts.set(hosts);
    }
}

/// The master alone: the words it does not own read as written.
impl<S: AnalogSpace> Answers for AnalogMaster<S> {
    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        Self::read(self, block, read);
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        Self::written(self, block, write);
    }
}

/// One command of the bus: its host, its direction, its register, and its
/// byte: a write's as written, a read's as its host's last idle read of the
/// control word found it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Command {
    /// The host that published it.
    pub host: Host,
    /// Read or write.
    pub direction: ReadWrite,
    /// The analog register it addresses.
    pub address: Address,
    /// Its byte.
    pub byte: u8,
}

/// The command one access of a host's control word holds, read alone: a
/// write's as written, a read's byte as the word was found (a busy poll's
/// data field too); `None` for every other access. The order of a
/// record's accesses is [`bus_view`]'s.
pub fn command_of(access: &Access) -> Option<Command> {
    let host = control_word(access)?;
    let (direction, address, byte) = command(access.value, host)?;
    Some(Command {
        host,
        direction,
        address,
        byte,
    })
}

/// One entry of the bus's view beside the record's accesses: a command of
/// the bus, or a mark of the test.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OnTheBus<M> {
    /// A command of the bus, in place of the write that published it.
    Command(Command),
    /// A mark of the test.
    Mark(M),
}

/// The bus's level of a journal's `entries`: each write of a host's control
/// word becomes its command, the reads of that word (the busy poll) leave,
/// and every other access, every fence and mark and what is asked of time, a
/// busy poll among it, stay where they were. Each entry of
/// the view comes with the index of the record's entry it stands for (a
/// command's is its write), so a comparison by the view
/// (`compare_runs_by`) names the step a difference lies in.
pub fn bus_view<M: Copy>(entries: &[Entry<M>]) -> Vec<(EntryIndex, Entry<OnTheBus<M>>)> {
    let mut view = Vec::with_capacity(entries.len());
    // The view's index of each host's last read command.
    let mut reading: [Option<usize>; 2] = [None, None];
    for (at, entry) in entries.iter().enumerate() {
        let at = EntryIndex::new(at);
        let access = match *entry {
            Entry::Mark(mark) => {
                view.push((at, Entry::Mark(OnTheBus::Mark(mark))));
                continue;
            }
            Entry::Fence(fence) => {
                view.push((at, Entry::Fence(fence)));
                continue;
            }
            Entry::Spun(length) => {
                view.push((at, Entry::Spun(length)));
                continue;
            }
            Entry::Asked(asked) => {
                view.push((at, Entry::Asked(asked)));
                continue;
            }
            Entry::Access(access) => access,
        };
        let Some(host) = control_word(&access) else {
            view.push((at, Entry::Access(access)));
            continue;
        };
        let slot = match host {
            Host::Host0 => &mut reading[0],
            Host::Host1 => &mut reading[1],
        };
        let Some((direction, address, byte)) = command(access.value, host) else {
            continue;
        };
        match access.direction {
            Direction::Write => {
                *slot = match direction {
                    ReadWrite::Read => Some(view.len()),
                    ReadWrite::Write => None,
                };
                view.push((
                    at,
                    Entry::Mark(OnTheBus::Command(Command {
                        host,
                        direction,
                        address,
                        byte,
                    })),
                ));
            }
            Direction::Read if !busy(access.value, host) => {
                if let Some((_, Entry::Mark(OnTheBus::Command(command)))) =
                    slot.and_then(|index| view.get_mut(index))
                {
                    command.byte = byte;
                }
            }
            Direction::Read => {}
        }
    }
    view
}

/// The host whose control word `access` reaches, a whole word.
fn control_word(access: &Access) -> Option<Host> {
    match access.width {
        Width::Word => host_of(access.region, access.offset),
        Width::Byte => None,
    }
}

/// The host whose control word is at `offset` of `region`.
fn host_of(region: Region, offset: Offset) -> Option<Host> {
    if region != I2C_ANA_MST {
        return None;
    }
    match offset.get() / 4 {
        word if word == offset!(i2c0_ctrl::OFFSET).get() / 4 => Some(Host::Host0),
        word if word == offset!(i2c1_ctrl::OFFSET).get() / 4 => Some(Host::Host1),
        _ => None,
    }
}

/// A copy of the master holding `word` as `host`'s control word.
fn copy(word: u32, host: Host) -> [u32; WORDS] {
    let mut words = [0; WORDS];
    let offset = match host {
        Host::Host0 => i2c0_ctrl::OFFSET,
        Host::Host1 => i2c1_ctrl::OFFSET,
    };
    if let Some(slot) = words.get_mut(offset / 4) {
        *slot = word;
    }
    words
}

/// Whether `written`, a host's control word, is that host's reset: its start-or-reset bit and no
/// other. A command names a register's block beside it, and no block has the number zero.
fn is_reset(written: u32, host: Host) -> bool {
    let bit = match host {
        Host::Host0 => i2c0_ctrl::START_OR_RESET_MASK,
        Host::Host1 => i2c1_ctrl::START_OR_RESET_MASK,
    };
    written == bit
}

/// The command a host's control word holds, read by the PAC's accessors
/// over a copy of the master: its direction, its register and its data.
fn command(written: u32, host: Host) -> Option<(ReadWrite, Address, u8)> {
    let mut words = copy(written, host);
    let master = I2cAnaMst::host(&mut words).ok()?;
    Some(match host {
        Host::Host0 => {
            let word = master.read_i2c0_ctrl();
            (
                word.read_write(),
                Address::new(word.slave_addr(), word.slave_reg_addr()),
                word.data(),
            )
        }
        Host::Host1 => {
            let word = master.read_i2c1_ctrl();
            (
                word.read_write(),
                Address::new(word.slave_addr(), word.slave_reg_addr()),
                word.data(),
            )
        }
    })
}

/// Whether a host's control word as read holds its busy bit, by the PAC's
/// getter over a copy of the master.
fn busy(read: u32, host: Host) -> bool {
    let mut words = copy(read, host);
    I2cAnaMst::host(&mut words).is_ok_and(|master| match host {
        Host::Host0 => master.read_i2c0_ctrl().i2c0_busy(),
        Host::Host1 => master.read_i2c1_ctrl().i2c1_busy(),
    })
}

/// `word` with a host's busy bit set in its control word. The bit is
/// read-only, so the PAC gives it no setter: a busy read is placed at its
/// generated start.
const fn with_busy(host: Host, word: u32) -> u32 {
    match host {
        Host::Host0 => U32::<{ i2c0_ctrl::I2C0_BUSY_WIDTH }>::ONES
            .place::<{ i2c0_ctrl::I2C0_BUSY_START }>(word),
        Host::Host1 => U32::<{ i2c1_ctrl::I2C1_BUSY_WIDTH }>::ONES
            .place::<{ i2c1_ctrl::I2C1_BUSY_START }>(word),
    }
}

/// A host's control word as an idle read finds it: the command's fields
/// written by the PAC's accessors over a copy of the master.
fn word(host: Host, direction: ReadWrite, address: Address, data: u8) -> u32 {
    let mut words = [0; WORDS];
    let offset = match host {
        Host::Host0 => i2c0_ctrl::OFFSET,
        Host::Host1 => i2c1_ctrl::OFFSET,
    };
    if let Ok(mut master) = I2cAnaMst::host(&mut words) {
        match host {
            Host::Host0 => master.write_i2c0_ctrl(|w| {
                w.set_slave_addr(address.block())
                    .set_slave_reg_addr(address.index())
                    .set_data(data)
                    .set_read_write(direction);
            }),
            Host::Host1 => master.write_i2c1_ctrl(|w| {
                w.set_slave_addr(address.block())
                    .set_slave_reg_addr(address.index())
                    .set_data(data)
                    .set_read_write(direction);
            }),
        }
    }
    words.get(offset / 4).copied().unwrap_or(0)
}
