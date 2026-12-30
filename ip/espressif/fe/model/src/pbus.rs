//! PBUS as a device model for the journal of
//! register accesses: it is told of the writes of the words it owns and
//! answers their reads; every other word reads as written. A model holds
//! what its device holds now, in cells, and reads a written field through
//! the PAC's host placement over a copy of the word, never by a mask.

use core::cell::Cell;

use alloc::vec::Vec;

use oer_ip_espressif_fe_block::registers::pbus_command::{Path, Selector};
use oer_ip_espressif_fe_block::registers::{
    self as fe, pbus_command, read_result_0, status_clock_force,
};
use oer_portable_machine_model::{
    BlockWords, Read, RunInstant, Write, host_idle::HostIdle, offset,
};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U32;

/// The words of the front-end block a copy holds: the block's window.
const FE_WORDS: usize = oer_ip_espressif_fe_block::registers::SIZE / 4;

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
    /// Each command busy at this many reads of the status behind its publication, then idle: for two runs whose
    /// clocks count otherwise and which read the word alike.
    BusyReads(u32),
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
/// SOURCE(esp32s31): ROM_REV0_PHY_PBUS (`phy_pbus_force_test` at `0x2f824228`: the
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
    /// The reads of the status since the last publication; none before the first.
    reads_since: Cell<Option<u32>>,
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
            reads_since: Cell::new(None),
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
            self.reads_since.set(Some(0));
            let mut published = self.published.take();
            published.push(Published {
                selector,
                path,
                value,
            });
            self.published.set(published);
        }
    }

    /// `read` comes: what the device holds then in a word of its own is put into `block`.
    pub fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        if let Some((said, word)) = self.found(read) {
            block.put(read.offset, said, word);
        }
    }

    /// The word `read` finds if it is the status word, with the busy bit the script gives, or the
    /// result.
    fn found(&self, read: &Read) -> Option<(u32, u32)> {
        if read.offset.get() / 4 == offset!(read_result_0::OFFSET).get() / 4 {
            use read_result_0::{
                BITS_9_17_OPAQUE_MASK as FIRST, BITS_9_17_OPAQUE_START,
                RESULT_WINDOW_0_RX_DCO_MASK as SECOND, RESULT_WINDOW_0_RX_DCO_START,
            };
            let [first, second] = self.bb_results?.map(u32::from);
            // Each value's low bits that its field holds.
            return Some((
                FIRST | SECOND,
                (first << BITS_9_17_OPAQUE_START) & FIRST
                    | (second << RESULT_WINDOW_0_RX_DCO_START) & SECOND,
            ));
        }
        if read.offset.get() / 4 != offset!(status_clock_force::OFFSET).get() / 4 {
            return None;
        }
        let earlier = self.reads_since.get();
        self.reads_since
            .set(earlier.map(|reads| reads.saturating_add(1)));
        let idle = match self.script {
            PbusScript::BusyReads(busy) => earlier.is_none_or(|reads| reads >= busy),
            PbusScript::Idle(idle) => idle.idle(read.now, self.command_word_at.get()),
            PbusScript::StuckFrom(command) => self.commands() <= command,
            PbusScript::BusyAfter { command, busy } => {
                self.commands() != command.saturating_add(1)
                    || HostIdle::AfterEachCommand(busy).idle(read.now, self.published_at.get())
            }
        };
        self.busy_at_last_read.set(Some(!idle));
        let busy = status_clock_force::BUSY_MASK;
        Some((busy, if idle { 0 } else { busy }))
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
