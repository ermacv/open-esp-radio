//! PBUS and the modem's Wi-Fi enable as device models for the journal of
//! register accesses: each is told of the writes of the words it owns and
//! answers their reads; every other word reads as written. A model holds
//! what its device holds now, in cells, and reads a written field through
//! the PAC's host placement over a copy of the word, never by a mask.

use core::cell::Cell;

use alloc::vec::Vec;

use oer_ip_espressif_fe_block::registers::pbus_command::{Path, Selector};
use oer_ip_espressif_fe_block::registers::{
    self as fe, pbus_command, read_result_0, status_clock_force,
};
use oer_portable_machine_model::{Read, RunInstant, Write, offset};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::{
    instances,
    modem_syscon::{ModemSysconRadio, wifi_bb_cfg},
};

use crate::host_idle::HostIdle;

/// The words of the front-end block a copy holds: the block's window.
const FE_WORDS: usize = instances::fe::SIZE / 4;
/// The words of the modem's system configuration a copy holds.
const MODEM_SYSCON_WORDS: usize = instances::modem_syscon::SIZE / 4;

/// When a force test's status reads idle (made up for a test: the device
/// gives no count of its own).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PbusScript {
    /// Idle as [`HostIdle`] says, by the run's time: a command is a write of
    /// the command word.
    Idle(HostIdle),
    /// Idle for the commands before this one, counted from 0, and busy from
    /// it on.
    StuckFrom(usize),
    /// The command counted from 0 busy for `busy` from its publication,
    /// then idle; every other command idle at its first read. A command
    /// written over it while its transaction bit is set is no new command:
    /// it finds the status as that one leaves it.
    BusyAfter { command: usize, busy: Duration },
}

/// A force test as PBUS saw it published: its command's selector and path
/// fields and its value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Published {
    pub selector: U32<4>,
    pub path: U32<2>,
    pub value: u16,
}

impl Published {
    /// The test of `value` at the point of `selector` on `path`, as
    /// published.
    pub fn at(selector: Selector, path: Path, value: u16) -> Self {
        Self {
            selector: U32::from(selector),
            path: U32::from(path),
            value,
        }
    }
}

/// PBUS's force test as its device holds it.
///
/// - A write of the command word whose transaction bit rises (set where the
///   word as last written held it clear) publishes a force test; a write
///   that carries the bit along, set before and after (a mode's write, or a
///   command written over one still open), publishes none. Any
///   write of the word is the command the script's time counts from.
/// - The status word's busy bit reads as the script says at the read's
///   time.
/// - A published force test holds its value at its point, the command's
///   selector and path fields, until the next test of that point.
/// - The BB group's two results read as the run scripts them, or as
///   written (made up for a test: what the paths carry is the receiver's).
///
/// SOURCE: ROM_REV0_PHY_PBUS (`phy_pbus_force_test` at `0x2f824228`: the
/// publication, the busy poll on `STATUS_CLOCK_FORCE.BUSY`, the clear of the
/// transaction bit after each command, so that each command is the bit's
/// rise), HW_S31_PBUS_STARTS_ON_THE_RISE_20261223 (a command over the set
/// bit is not taken), ROM_REV0_PHY_PBUS (`phy_pbus_rd` reads the BB group's
/// results from
/// `READ_RESULT_0`), ROM_REV0_PHY_RX_DCO (each code forced at its point and
/// measured under it).
pub struct Pbus {
    script: PbusScript,
    /// The BB group's first and second results; none: as written.
    bb_results: Option<[u16; 2]>,
    /// The run's time of the last write of the command word; none before
    /// the first.
    command_word_at: Cell<Option<RunInstant>>,
    /// The force tests published, in their order.
    published: Cell<Vec<Published>>,
    /// The run's time of the last publication; none before the first.
    published_at: Cell<Option<RunInstant>>,
    /// Whether the last write of the command word set its transaction bit.
    open: Cell<bool>,
    /// Whether the last read of the status found it busy; none before the
    /// first.
    busy_at_last_read: Cell<Option<bool>>,
}

impl core::fmt::Debug for Pbus {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Pbus")
            .field("script", &self.script)
            .field("commands", &self.commands())
            .field("open", &self.open.get())
            .finish_non_exhaustive()
    }
}

impl Pbus {
    /// PBUS idle, its status read as `script` says.
    pub const fn new(script: PbusScript) -> Self {
        Self::with_bb_results(script, None)
    }

    /// PBUS idle, its status read as `script` says, the BB group's first
    /// and second results reading `bb_results` (none: as written).
    pub const fn with_bb_results(script: PbusScript, bb_results: Option<[u16; 2]>) -> Self {
        Self {
            script,
            bb_results,
            command_word_at: Cell::new(None),
            published: Cell::new(Vec::new()),
            published_at: Cell::new(None),
            open: Cell::new(false),
            busy_at_last_read: Cell::new(None),
        }
    }

    /// The force tests published so far.
    pub fn commands(&self) -> usize {
        let published = self.published.take();
        let commands = published.len();
        self.published.set(published);
        commands
    }

    /// The force tests published so far, in their order.
    pub fn published(&self) -> Vec<Published> {
        let published = self.published.take();
        let copy = published.clone();
        self.published.set(published);
        copy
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

    /// The value the last force test of the point of `selector` on `path`
    /// held there; none before its first.
    pub fn forced(&self, selector: Selector, path: Path) -> Option<u16> {
        let at = Published::at(selector, path, 0);
        let published = self.published.take();
        let held = published
            .iter()
            .rev()
            .find(|test| (test.selector, test.path) == (at.selector, at.path))
            .map(|test| test.value);
        self.published.set(published);
        held
    }

    /// Told of `write`: a write of the command word.
    pub fn written(&self, write: &Write) {
        if write.offset.get() / 4 != offset!(pbus_command::OFFSET).get() / 4 {
            return;
        }
        self.command_word_at.set(Some(write.now));
        let Some((open, selector, path, value)) =
            with_fe(write.word, pbus_command::OFFSET, |pbus| {
                let command = pbus.read_pbus_command();
                (
                    command.transaction_start(),
                    command.selector(),
                    command.path(),
                    command.test_value().get(),
                )
            })
        else {
            return;
        };
        let was_open = self.open.replace(open);
        let rises = open && !was_open;
        // The test value's field is narrower than a halfword: it fits.
        if let (true, Ok(value)) = (rises, u16::try_from(value)) {
            self.published_at.set(Some(write.now));
            let mut published = self.published.take();
            published.push(Published {
                selector,
                path,
                value,
            });
            self.published.set(published);
        }
    }

    /// The answer of `read` if it reads the status word: what was written,
    /// with the busy bit the script gives.
    pub fn answer(&self, read: &Read) -> Option<u32> {
        if read.offset.get() / 4 == offset!(read_result_0::OFFSET).get() / 4 {
            // Both results are read-only fields: placed at their generated
            // starts over the word as written, each value's low bits that
            // its field holds.
            use read_result_0::{
                BITS_9_17_OPAQUE_START, BITS_9_17_OPAQUE_WIDTH, RESULT_WINDOW_0_RX_DCO_START,
                RESULT_WINDOW_0_RX_DCO_WIDTH,
            };
            let [first, second] = self.bb_results?;
            let first = U32::<BITS_9_17_OPAQUE_WIDTH>::field::<0>(u32::from(first));
            let second = U32::<RESULT_WINDOW_0_RX_DCO_WIDTH>::field::<0>(u32::from(second));
            return Some(second.place::<RESULT_WINDOW_0_RX_DCO_START>(
                first.place::<BITS_9_17_OPAQUE_START>(read.written()),
            ));
        }
        if read.offset.get() / 4 != offset!(status_clock_force::OFFSET).get() / 4 {
            return None;
        }
        let idle = match self.script {
            PbusScript::Idle(idle) => idle.idle(read.now, self.command_word_at.get()),
            PbusScript::StuckFrom(command) => self.commands() <= command,
            PbusScript::BusyAfter { command, busy } => {
                self.commands() != command.saturating_add(1)
                    || HostIdle::AfterEachCommand(busy).idle(read.now, self.published_at.get())
            }
        };
        self.busy_at_last_read.set(Some(!idle));
        with_fe_mut(read.written(), status_clock_force::OFFSET, |pbus| {
            pbus.modify_status_clock_force(|w| {
                w.assign_busy(!idle);
            });
        })
    }
}

/// `read` of the PBUS part over a copy of the front end whose word at
/// `offset` is `word`.
fn with_fe<R>(
    word: u32,
    offset: usize,
    read: impl FnOnce(&fe::Pbus<oer_portable_machine_mmio::Host<'_>>) -> R,
) -> Option<R> {
    let mut words = [0; FE_WORDS];
    *words.get_mut(offset / 4)? = word;
    fe::Pbus::host(&mut words).ok().map(|pbus| read(&pbus))
}

/// The word at `offset` of a copy of the front end whose word there is
/// `word`, after `change` of the PBUS part over it.
fn with_fe_mut(
    word: u32,
    offset: usize,
    change: impl FnOnce(&mut fe::Pbus<oer_portable_machine_mmio::Host<'_>>),
) -> Option<u32> {
    let mut words = [0; FE_WORDS];
    *words.get_mut(offset / 4)? = word;
    change(&mut fe::Pbus::host(&mut words).ok()?);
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
        if write.offset.get() / 4 != offset!(wifi_bb_cfg::OFFSET).get() / 4 {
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
    pub fn answer(&self, read: &Read) -> Option<u32> {
        if read.offset.get() / 4 != offset!(wifi_bb_cfg::OFFSET).get() / 4 {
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
