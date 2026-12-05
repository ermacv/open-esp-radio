//! The analog I2C master as a device model for the journal of register
//! accesses: told of each write of a host's control word, it holds the
//! command it published, the analog register file its write commands left
//! and the counts its answers need; it answers the reads of the two control
//! words. Every other word of the master reads as written. It reads a
//! written field through the PAC's host placement over a copy of the word,
//! never by a mask.

use core::cell::Cell;
use std::collections::BTreeMap;

use oer_chips_esp32s31_pac::{
    analog_i2c::{Address, Host},
    i2c_ana_mst::{I2cAnaMst, dictionaries::ReadWrite, i2c0_ctrl, i2c1_ctrl},
    instances,
};
use oer_tools_test_journal::{Answers, Read, Write};

use crate::radio::phy::registers::journal::HostIdle;

/// The words of the master a copy holds: its block's window.
const WORDS: usize = instances::i2c_ana_mst::SIZE / 4;

/// When a host reads busy (made up for a test: the device gives no count
/// of its own).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostScript {
    /// Idle as [`HostIdle`] says of each host's control word: a command is
    /// a write of the word, the reads counted are that word's.
    Idle(HostIdle),
    /// Idle for the commands of either host before this one, counted from
    /// 0, and busy from it on.
    StuckFrom(usize),
    /// Idle but for the first `reads` reads of the host's word after each
    /// of `commands`, counted from 0 over both hosts: completions that run
    /// out, each host idle again after them.
    BusyAfter {
        commands: &'static [usize],
        reads: u32,
    },
}

/// A read command as the analog register it addresses meets it: what the
/// script's byte may depend on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Register {
    /// The register the command reads.
    pub address: Address,
    /// The read commands of this register published before this one.
    pub earlier: u32,
    /// The byte the last write command to this register left; none before
    /// the first.
    pub stored: Option<u8>,
}

impl Register {
    /// The byte a write left, zero before the first: the register file
    /// alone.
    pub const fn stored_or_zero(self) -> u8 {
        match self.stored {
            Some(byte) => byte,
            None => 0,
        }
    }
}

/// The byte script of a master whose registers read as written.
pub type AsStored = fn(Register) -> u8;

/// One host's counts.
#[derive(Clone, Copy, Debug, Default)]
struct HostCounts {
    /// The reads of its control word so far.
    reads: u32,
    /// The reads of its control word since its last write; none before the
    /// first.
    since_command: Option<u32>,
}

/// The analog I2C master: two hosts, each publishing a command at a write
/// of its control word, and the analog register file behind them.
///
/// - A write of a host's control word publishes a command: read or write,
///   its register, and for a write the byte, which the register file then
///   holds.
/// - A read of the word answers its busy bit as the script says; idle, a
///   read command finds the byte `bytes` gives for its register in the
///   word's data field.
///
/// SOURCE: ROM_REV0_PHY_I2C (`phy_chip_i2c_readReg_org` at 0x2f829ffa, the
/// command and its busy poll and data; `phy_chip_i2c_writeReg` at
/// 0x2f82a30e), BX12_S31_I2C_HOST_PUBLICATION_20261027
/// (`chips/esp32s31/registers/evidence/bx-irq-123-131.toml`).
pub struct AnalogMaster<F> {
    script: HostScript,
    bytes: F,
    hosts: Cell<[HostCounts; 2]>,
    /// The commands published, over both hosts.
    commands: Cell<usize>,
    /// Whether the last read of a host's control word found it busy; none
    /// before the first.
    busy_at_last_read: Cell<Option<bool>>,
    /// The bytes write commands left, by register.
    registers: Cell<BTreeMap<Address, u8>>,
    /// The read commands published, by register.
    reads: Cell<BTreeMap<Address, u32>>,
}

impl<F> core::fmt::Debug for AnalogMaster<F> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("AnalogMaster")
            .field("script", &self.script)
            .field("commands", &self.commands.get())
            .field("busy_at_last_read", &self.busy_at_last_read.get())
            .finish_non_exhaustive()
    }
}

impl AnalogMaster<AsStored> {
    /// A master whose hosts read idle at once and whose registers read as
    /// written: the model of a run that does not script the bus.
    pub const fn idle() -> Self {
        Self::new(
            HostScript::Idle(HostIdle::AtFirstRead),
            Register::stored_or_zero,
        )
    }
}

impl<F: Fn(Register) -> u8> AnalogMaster<F> {
    /// The master with no command published, its hosts as `script` says, a
    /// read command's byte as `bytes` gives it.
    pub const fn new(script: HostScript, bytes: F) -> Self {
        Self {
            script,
            bytes,
            hosts: Cell::new(
                [HostCounts {
                    reads: 0,
                    since_command: None,
                }; 2],
            ),
            commands: Cell::new(0),
            busy_at_last_read: Cell::new(None),
            registers: Cell::new(BTreeMap::new()),
            reads: Cell::new(BTreeMap::new()),
        }
    }

    /// The commands published so far, over both hosts.
    pub fn commands(&self) -> usize {
        self.commands.get()
    }

    /// Whether the last read of a host's control word found it busy; none
    /// before the first.
    pub fn busy_at_last_read(&self) -> Option<bool> {
        self.busy_at_last_read.get()
    }

    /// The byte the last write command to `address` left; none before the
    /// first.
    pub fn register(&self, address: Address) -> Option<u8> {
        let registers = self.registers.take();
        let byte = registers.get(&address).copied();
        self.registers.set(registers);
        byte
    }

    /// The read commands of `address` published so far.
    pub fn reads_of(&self, address: Address) -> u32 {
        let reads = self.reads.take();
        let count = reads.get(&address).copied().unwrap_or(0);
        self.reads.set(reads);
        count
    }

    /// Told of `write`: a write of a host's control word publishes its
    /// command.
    pub fn written(&self, write: &Write) {
        let Some(host) = host_of(write.block, write.offset) else {
            return;
        };
        self.update(host, |counts| counts.since_command = Some(0));
        self.commands.set(self.commands.get().saturating_add(1));
        let Some((direction, address, data)) = command(write.word, host) else {
            return;
        };
        match direction {
            ReadWrite::Write => {
                let mut registers = self.registers.take();
                registers.insert(address, data);
                self.registers.set(registers);
            }
            ReadWrite::Read => {
                let mut reads = self.reads.take();
                let count = reads.entry(address).or_insert(0);
                *count = count.saturating_add(1);
                self.reads.set(reads);
            }
        }
    }

    /// The answer of `read` if it reads a host's control word: the command
    /// as written, busy as the script says, and idle after a read command
    /// the register's byte in its data field.
    pub fn answer(&self, read: &Read<'_>) -> Option<u32> {
        let host = host_of(read.block, read.offset)?;
        let counts = self.counts(host);
        self.update(host, |counts| {
            counts.reads = counts.reads.saturating_add(1);
            counts.since_command = counts.since_command.map(|reads| reads.saturating_add(1));
        });
        let idle = match self.script {
            HostScript::Idle(idle) => idle.idle(counts.reads, counts.since_command),
            HostScript::StuckFrom(command) => self.commands.get() <= command,
            HostScript::BusyAfter { commands, reads } => {
                let published = self.commands.get();
                !commands
                    .iter()
                    .any(|&command| published == command.saturating_add(1))
                    || counts.since_command.is_none_or(|since| since >= reads)
            }
        };
        self.busy_at_last_read.set(Some(!idle));
        let (direction, address, data) = command(read.written(), host)?;
        let data = match (idle, direction) {
            (true, ReadWrite::Read) => {
                let earlier = self.reads_of(address).saturating_sub(1);
                (self.bytes)(Register {
                    address,
                    earlier,
                    stored: self.register(address),
                })
            }
            _ => data,
        };
        Some(word(host, direction, address, data, !idle))
    }

    fn counts(&self, host: Host) -> HostCounts {
        let hosts = self.hosts.get();
        match host {
            Host::Host0 => hosts[0],
            Host::Host1 => hosts[1],
        }
    }

    fn update(&self, host: Host, change: impl FnOnce(&mut HostCounts)) {
        let mut hosts = self.hosts.get();
        match host {
            Host::Host0 => change(&mut hosts[0]),
            Host::Host1 => change(&mut hosts[1]),
        }
        self.hosts.set(hosts);
    }
}

/// The master alone: the words it does not own read as written.
impl<F: Fn(Register) -> u8> Answers for AnalogMaster<F> {
    fn written(&self, write: &Write) {
        Self::written(self, write);
    }

    fn answer(&self, read: &Read<'_>) -> u32 {
        Self::answer(self, read).unwrap_or_else(|| read.written())
    }
}

/// The host whose control word is at `offset` of `block`.
fn host_of(block: &str, offset: usize) -> Option<Host> {
    if block != "i2c_ana_mst" {
        return None;
    }
    match offset / 4 {
        word if word == i2c0_ctrl::OFFSET / 4 => Some(Host::Host0),
        word if word == i2c1_ctrl::OFFSET / 4 => Some(Host::Host1),
        _ => None,
    }
}

/// The command a host's control word holds, read by the PAC's accessors
/// over a copy of the master: its direction, its register and its data.
fn command(written: u32, host: Host) -> Option<(ReadWrite, Address, u8)> {
    let mut words = [0; WORDS];
    let offset = match host {
        Host::Host0 => i2c0_ctrl::OFFSET,
        Host::Host1 => i2c1_ctrl::OFFSET,
    };
    *words.get_mut(offset / 4)? = written;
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

/// A host's control word as a read finds it: the command's fields written
/// by the PAC's accessors over a copy of the master, and the busy bit.
/// The busy bit is read-only, so the PAC gives it no setter: it is placed
/// by its generated mask.
fn word(host: Host, direction: ReadWrite, address: Address, data: u8, busy: bool) -> u32 {
    let mut words = [0; WORDS];
    let (offset, mask) = match host {
        Host::Host0 => (i2c0_ctrl::OFFSET, i2c0_ctrl::I2C0_BUSY_MASK),
        Host::Host1 => (i2c1_ctrl::OFFSET, i2c1_ctrl::I2C1_BUSY_MASK),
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
    let word = words.get(offset / 4).copied().unwrap_or(0);
    if busy { word | mask } else { word }
}
