//! PBUS and the modem's Wi-Fi enable as device models for the journal of
//! register accesses: each is told of the writes of the words it owns and
//! answers their reads; every other word reads as written. A model holds
//! what its device holds now, in cells, and reads a written field through
//! the PAC's host placement over a copy of the word, never by a mask.

use core::cell::Cell;

use oer_chips_esp32s31_pac::{
    fe::{PhyPbus, pbus_command, status_clock_force},
    instances,
    modem_syscon::{ModemSysconRadio, wifi_bb_cfg},
};
use oer_tools_test_journal::{Read, Write};

use crate::radio::phy::registers::journal::HostIdle;
use crate::regions;

/// The words of the front-end block a copy holds: the block's window.
const FE_WORDS: usize = instances::fe::SIZE / 4;
/// The words of the modem's system configuration a copy holds.
const MODEM_SYSCON_WORDS: usize = instances::modem_syscon::SIZE / 4;

/// When a force test's status reads idle (made up for a test: the device
/// gives no count of its own).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PbusScript {
    /// Idle as [`HostIdle`] says: a command is a write of the command word,
    /// and the reads counted are the status word's.
    Idle(HostIdle),
    /// Idle for the commands before this one, counted from 0, and busy from
    /// it on.
    StuckFrom(usize),
}

/// PBUS's force test as its device holds it.
///
/// - A write of the command word that sets its transaction bit publishes a
///   force test; any write of the word starts the status's count again.
/// - The status word's busy bit reads as the script says.
///
/// SOURCE: ROM_REV0_PHY_PBUS (`phy_pbus_force_test` at `0x2f824228`: the
/// publication, the busy poll on `STATUS_CLOCK_FORCE.BUSY`, the clear of the
/// transaction bit).
#[derive(Debug)]
pub struct Pbus {
    script: PbusScript,
    /// The reads of the status word so far.
    status_reads: Cell<u32>,
    /// The reads of the status word since the last write of the command
    /// word; none before the first.
    reads_since_command_word: Cell<Option<u32>>,
    /// The force tests published.
    commands: Cell<usize>,
    /// Whether the last write of the command word set its transaction bit.
    open: Cell<bool>,
    /// Whether the last read of the status found it busy; none before the
    /// first.
    busy_at_last_read: Cell<Option<bool>>,
}

impl Pbus {
    /// PBUS idle, its status read as `script` says.
    pub const fn new(script: PbusScript) -> Self {
        Self {
            script,
            status_reads: Cell::new(0),
            reads_since_command_word: Cell::new(None),
            commands: Cell::new(0),
            open: Cell::new(false),
            busy_at_last_read: Cell::new(None),
        }
    }

    /// The force tests published so far.
    pub fn commands(&self) -> usize {
        self.commands.get()
    }

    /// Whether the last write of the command word left a transaction open.
    pub fn open(&self) -> bool {
        self.open.get()
    }

    /// Whether the last read of the status found it busy; none before the
    /// first.
    pub fn busy_at_last_read(&self) -> Option<bool> {
        self.busy_at_last_read.get()
    }

    /// Told of `write`: a write of the command word.
    pub fn written(&self, write: &Write) {
        if write.region != regions::FE || write.offset / 4 != pbus_command::OFFSET / 4 {
            return;
        }
        self.reads_since_command_word.set(Some(0));
        let Some(open) = with_fe(write.word, pbus_command::OFFSET, |pbus| {
            pbus.read_pbus_command().transaction_start()
        }) else {
            return;
        };
        self.open.set(open);
        if open {
            self.commands.set(self.commands.get().saturating_add(1));
        }
    }

    /// The answer of `read` if it reads the status word: what was written,
    /// with the busy bit the script gives.
    pub fn answer(&self, read: &Read<'_>) -> Option<u32> {
        if read.region != regions::FE || read.offset / 4 != status_clock_force::OFFSET / 4 {
            return None;
        }
        let earlier = self.status_reads.get();
        self.status_reads.set(earlier.saturating_add(1));
        let since = self.reads_since_command_word.get();
        self.reads_since_command_word
            .set(since.map(|reads| reads.saturating_add(1)));
        let idle = match self.script {
            PbusScript::Idle(idle) => idle.idle(earlier, since),
            PbusScript::StuckFrom(command) => self.commands.get() <= command,
        };
        self.busy_at_last_read.set(Some(!idle));
        with_fe_mut(read.written(), status_clock_force::OFFSET, |pbus| {
            pbus.modify_status_clock_force(|w| {
                w.set_busy(!idle);
            });
        })
    }
}

/// `read` of the PBUS part over a copy of the front end whose word at
/// `offset` is `word`.
fn with_fe<R>(
    word: u32,
    offset: usize,
    read: impl FnOnce(&PhyPbus<oer_portable_mmio::Host<'_>>) -> R,
) -> Option<R> {
    let mut words = [0; FE_WORDS];
    *words.get_mut(offset / 4)? = word;
    PhyPbus::host(&mut words).ok().map(|pbus| read(&pbus))
}

/// The word at `offset` of a copy of the front end whose word there is
/// `word`, after `change` of the PBUS part over it.
fn with_fe_mut(
    word: u32,
    offset: usize,
    change: impl FnOnce(&mut PhyPbus<oer_portable_mmio::Host<'_>>),
) -> Option<u32> {
    let mut words = [0; FE_WORDS];
    *words.get_mut(offset / 4)? = word;
    change(&mut PhyPbus::host(&mut words).ok()?);
    words.get(offset / 4).copied()
}

/// The Wi-Fi baseband's enable: as the modem's owner left it before a run
/// (made up for a test: the owner's set-up is outside the PHY's runs), then
/// as a write of the word sets it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WifiBaseband {
    Enabled,
    Disabled,
}

/// The modem's enables, of which the PHY reads the Wi-Fi baseband's.
///
/// SOURCE: ROM_REV0_PHY_PBUS (`phy_pbus_force_mode` loads
/// `MODEM_SYSCON.WIFI_BB_CFG` and branches on `WIFI_ENABLE`).
#[derive(Debug)]
pub struct ModemEnables {
    wifi_baseband: Cell<WifiBaseband>,
}

impl ModemEnables {
    /// The enables with the Wi-Fi baseband's as its owner left it.
    pub const fn new(wifi_baseband: WifiBaseband) -> Self {
        Self {
            wifi_baseband: Cell::new(wifi_baseband),
        }
    }

    /// The Wi-Fi baseband's enable now.
    pub fn wifi_baseband(&self) -> WifiBaseband {
        self.wifi_baseband.get()
    }

    /// Told of `write`: a write of the configuration word sets the enable.
    pub fn written(&self, write: &Write) {
        if write.region != regions::MODEM_SYSCON || write.offset / 4 != wifi_bb_cfg::OFFSET / 4 {
            return;
        }
        let mut words = [0; MODEM_SYSCON_WORDS];
        let Some(word) = words.get_mut(wifi_bb_cfg::OFFSET / 4) else {
            return;
        };
        *word = write.word;
        let Ok(modem) = ModemSysconRadio::host(&mut words) else {
            return;
        };
        self.wifi_baseband
            .set(match modem.read_wifi_bb_cfg().wifi_enable() {
                wifi_bb_cfg::WifiEnable::Enabled => WifiBaseband::Enabled,
                wifi_bb_cfg::WifiEnable::Disabled => WifiBaseband::Disabled,
            });
    }

    /// The answer of `read` if it reads the configuration word: what was
    /// written, with the Wi-Fi baseband's enable as it stands.
    pub fn answer(&self, read: &Read<'_>) -> Option<u32> {
        if read.region != regions::MODEM_SYSCON || read.offset / 4 != wifi_bb_cfg::OFFSET / 4 {
            return None;
        }
        let mut words = [0; MODEM_SYSCON_WORDS];
        *words.get_mut(wifi_bb_cfg::OFFSET / 4)? = read.written();
        ModemSysconRadio::host(&mut words)
            .ok()?
            .modify_wifi_bb_cfg(|w| {
                w.set_wifi_enable(match self.wifi_baseband.get() {
                    WifiBaseband::Enabled => wifi_bb_cfg::WifiEnable::Enabled,
                    WifiBaseband::Disabled => wifi_bb_cfg::WifiEnable::Disabled,
                });
            });
        words.get(wifi_bb_cfg::OFFSET / 4).copied()
    }
}
