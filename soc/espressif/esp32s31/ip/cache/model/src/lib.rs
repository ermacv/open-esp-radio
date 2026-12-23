//! The L1 caches' host model (`CACHE`) for the journal of register
//! accesses: it answers the writes to the block's words and holds no line.
//!
//! - **Idle flags.** The autoload and preload of each core's instruction
//!   cache, the sync engine and the lock engine read ended, but the one a
//!   test silenced ([`Caches::silence`]).
//! - **A freeze.** A core's freeze flag reads done once its enable bit is
//!   written, and not done once the bit is cleared.
//! - **A core's fetch** ([`Caches::fetch`]): open, its bus shut, or
//!   suspended once a freeze took effect and was lifted with the bus shut.
//! - **A sync command.** A write of the command word that sets a command's
//!   bit starts it, with the map and the range the engine's words held
//!   ([`Started`]); the bit reads set and `SYNC_DONE` clear for the reads
//!   its [`Completion`] says, then the bit reads clear by itself and
//!   `SYNC_DONE` set.
//! - Every other word reads as written.
//!
//! SOURCE(esp32s31): ESP-IDF 4d80c1b2
//! `components/soc/esp32s31/register/soc/cache_reg.h:805-829` (a freeze and
//! its done flag), `:1574-1630` (the commands clear themselves; `SYNC_DONE`).
//! What a silenced flag stands for no source shows of the hardware: it is
//! the wait that must end by its bound.
#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_macros,
        clippy::disallowed_methods,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

extern crate alloc;
#[cfg(test)]
extern crate std;

use alloc::{boxed::Box, vec::Vec};
use core::cell::Cell;

use oer_portable_machine_mmio::Placement;
use oer_portable_machine_model::{Read, Region, Write, offset};
use oer_soc_espressif_esp32s31_pac::{
    cache::{
        self, CacheBoot, dictionaries::IbusAccess, l1_cache_freeze_ctrl as freeze, l1_icache_ctrl,
        l1_icache0_autoload_ctrl, l1_icache0_preload_ctrl, l1_icache1_autoload_ctrl,
        l1_icache1_preload_ctrl, lock_ctrl, sync_ctrl,
    },
    dictionaries::L1CacheMap,
    instances,
};

#[cfg(test)]
mod tests;

/// The words of the block a copy holds: its window.
const WORDS: usize = instances::cache::SIZE / 4;

/// One of the chip's cores, each with its own instruction cache.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Core {
    /// The boot hart's.
    Zero,
    /// The second.
    One,
}

/// A flag a wait polls.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Flag {
    /// The core's autoload ended.
    AutoloadEnded(Core),
    /// The core's preload ended.
    PreloadEnded(Core),
    /// The sync engine idle, and a command's end with it.
    SyncIdle,
    /// The lock engine idle.
    LockIdle,
    /// The core's freeze in effect.
    Frozen(Core),
    /// The core's freeze lifted.
    Thawed(Core),
}

/// When a started command ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Completion {
    /// After the command word read running this many times.
    AfterBusyReads(u32),
    /// Never: the command word reads running from the start on.
    Never,
}

/// The command a write started.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Command {
    /// Dirty lines written back.
    Writeback,
    /// Lines dropped.
    Invalidate,
    /// Any other the engine has, or several at once.
    Other,
}

/// A started command, as the engine's words held it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Started {
    /// The command.
    pub command: Command,
    /// The caches it acts on.
    pub map: L1CacheMap,
    /// Its range's first byte.
    pub start: u32,
    /// Its range's bytes.
    pub bytes: u32,
}

/// A core's instruction fetch, as its cache's words left it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fetch {
    /// The bus accesses the cache.
    Open,
    /// The bus is shut; nothing says the cache is at rest.
    Shut,
    /// The bus is shut and the cache's freeze took effect since.
    Freezing,
    /// The bus is shut and a freeze took effect and was lifted since.
    Suspended,
}

/// What a freeze's enable bit asks of its cache.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Asked {
    Freeze,
    Thaw,
}

impl Asked {
    /// By the enable bit `mask` of `word`.
    const fn of(word: u32, mask: u32) -> Self {
        if word & mask == 0 {
            Self::Thaw
        } else {
            Self::Freeze
        }
    }
}

/// The sync engine as its command word shows it.
#[derive(Clone, Copy, Debug)]
enum Engine {
    /// No command runs.
    Idle,
    /// The command of these bits runs, `left` running reads before its end.
    Running { bits: u32, left: Completion },
}

/// The caches.
pub struct Caches {
    region: Region,
    completion: Completion,
    /// Each word as it was last written; zero before.
    words: Box<[Cell<u32>]>,
    silent: Cell<Option<Flag>>,
    engine: Cell<Engine>,
    fetch: [Cell<Fetch>; 2],
}

impl Caches {
    /// The caches at the journal's `region`, every bus open and every
    /// engine idle, each command ending as `completion` says.
    pub fn new(region: Region, completion: Completion) -> Self {
        Self {
            region,
            completion,
            words: (0..WORDS).map(|_| Cell::new(0)).collect(),
            silent: Cell::new(None),
            engine: Cell::new(Engine::Idle),
            fetch: [Cell::new(Fetch::Open), Cell::new(Fetch::Open)],
        }
    }

    /// From now on `flag` does not come; one flag at a time.
    pub fn silence(&self, flag: Flag) {
        self.silent.set(Some(flag));
    }

    /// Every flag comes again.
    pub fn answer_all(&self) {
        self.silent.set(None);
    }

    /// `core`'s instruction fetch.
    pub const fn fetch(&self, core: Core) -> Fetch {
        self.fetch_of(core).get()
    }

    const fn fetch_of(&self, core: Core) -> &Cell<Fetch> {
        let [zero, one] = &self.fetch;
        match core {
            Core::Zero => zero,
            Core::One => one,
        }
    }

    fn silenced(&self, flag: Flag) -> bool {
        self.silent.get() == Some(flag)
    }

    /// Told of `write`: a write of the block keeps its word; the command
    /// it starts, if it starts one.
    pub fn written(&self, write: &Write) -> Option<Started> {
        if write.region != self.region {
            return None;
        }
        let word = usize::try_from(write.offset.get())
            .ok()
            .and_then(|offset| self.words.get(offset / 4))?;
        word.set(write.word);
        let mut copy: Vec<u32> = self.words.iter().map(Cell::get).collect();
        let words = cache::cache_host(&mut copy).ok()?.1;
        if write.offset == offset!(l1_icache_ctrl::OFFSET) {
            let gates = words.read_l1_icache_ctrl();
            self.bus(Core::Zero, gates.l1_icache_shut_ibus0());
            self.bus(Core::One, gates.l1_icache_shut_ibus1());
        }
        if write.offset == offset!(freeze::OFFSET) {
            for (core, mask) in [
                (Core::Zero, freeze::L1_ICACHE0_FREEZE_EN_MASK),
                (Core::One, freeze::L1_ICACHE1_FREEZE_EN_MASK),
            ] {
                self.freeze(core, Asked::of(write.word, mask));
            }
        }
        if write.offset == offset!(sync_ctrl::OFFSET) {
            self.command(write.word & sync_ctrl::COMMANDS, &words)
        } else {
            None
        }
    }

    fn bus(&self, core: Core, access: IbusAccess) {
        let fetch = self.fetch_of(core);
        fetch.set(match (access, fetch.get()) {
            (IbusAccess::Enabled, _) => Fetch::Open,
            (IbusAccess::Disabled, Fetch::Open) => Fetch::Shut,
            (IbusAccess::Disabled, shut) => shut,
        });
    }

    /// Told of what `core`'s freeze enable was last written to ask.
    fn freeze(&self, core: Core, asked: Asked) {
        let fetch = self.fetch_of(core);
        fetch.set(match (asked, fetch.get()) {
            (Asked::Freeze, Fetch::Shut | Fetch::Suspended)
                if !self.silenced(Flag::Frozen(core)) =>
            {
                Fetch::Freezing
            }
            (Asked::Thaw, Fetch::Freezing) if !self.silenced(Flag::Thawed(core)) => {
                Fetch::Suspended
            }
            (_, fetch) => fetch,
        });
    }

    fn command<P: Placement>(&self, bits: u32, words: &CacheBoot<P>) -> Option<Started> {
        let command = match bits {
            0 => return None,
            sync_ctrl::WRITEBACK_ENA_MASK => Command::Writeback,
            sync_ctrl::INVALIDATE_ENA_MASK => Command::Invalidate,
            _ => Command::Other,
        };
        self.engine.set(Engine::Running {
            bits,
            left: self.completion,
        });
        Some(Started {
            command,
            map: words.read_sync_map().sync_map(),
            start: words.read_sync_addr().sync_addr(),
            bytes: words.read_sync_size().sync_size().get(),
        })
    }

    /// The word `read` gets, or `None` when it is not the model's.
    pub fn answer(&self, read: &Read) -> Option<u32> {
        if read.region != self.region {
            return None;
        }
        let written = read.written();
        let ended = |mask: u32, flag| {
            Some(if self.silenced(flag) {
                written & !mask
            } else {
                written | mask
            })
        };
        if read.offset == offset!(l1_icache0_autoload_ctrl::OFFSET) {
            ended(
                l1_icache0_autoload_ctrl::L1_ICACHE0_AUTOLOAD_DONE_MASK,
                Flag::AutoloadEnded(Core::Zero),
            )
        } else if read.offset == offset!(l1_icache1_autoload_ctrl::OFFSET) {
            ended(
                l1_icache1_autoload_ctrl::L1_ICACHE1_AUTOLOAD_DONE_MASK,
                Flag::AutoloadEnded(Core::One),
            )
        } else if read.offset == offset!(l1_icache0_preload_ctrl::OFFSET) {
            ended(
                l1_icache0_preload_ctrl::L1_ICACHE0_PRELOAD_DONE_MASK,
                Flag::PreloadEnded(Core::Zero),
            )
        } else if read.offset == offset!(l1_icache1_preload_ctrl::OFFSET) {
            ended(
                l1_icache1_preload_ctrl::L1_ICACHE1_PRELOAD_DONE_MASK,
                Flag::PreloadEnded(Core::One),
            )
        } else if read.offset == offset!(lock_ctrl::OFFSET) {
            ended(lock_ctrl::LOCK_DONE_MASK, Flag::LockIdle)
        } else if read.offset == offset!(freeze::OFFSET) {
            const ZERO: u32 = freeze::L1_ICACHE0_FREEZE_DONE_MASK;
            const ONE: u32 = freeze::L1_ICACHE1_FREEZE_DONE_MASK;
            let zero = Asked::of(written, freeze::L1_ICACHE0_FREEZE_EN_MASK);
            let one = Asked::of(written, freeze::L1_ICACHE1_FREEZE_EN_MASK);
            Some(
                (written & !(ZERO | ONE))
                    | self.frozen(Core::Zero, zero, ZERO)
                    | self.frozen(Core::One, one, ONE),
            )
        } else if read.offset == offset!(sync_ctrl::OFFSET) {
            Some(self.engine(written))
        } else {
            None
        }
    }

    /// `core`'s freeze-done bit, `mask` or nothing: it follows the enable,
    /// but for a freeze or a thaw that never comes.
    fn frozen(&self, core: Core, asked: Asked, mask: u32) -> u32 {
        let done = match asked {
            Asked::Freeze => !self.silenced(Flag::Frozen(core)),
            Asked::Thaw => self.silenced(Flag::Thawed(core)),
        };
        if done { mask } else { 0 }
    }

    /// The command word, one read of a running command counted.
    fn engine(&self, written: u32) -> u32 {
        let rest = written & !(sync_ctrl::COMMANDS | sync_ctrl::SYNC_DONE_MASK);
        let running = match self.engine.get() {
            Engine::Idle
            | Engine::Running {
                left: Completion::AfterBusyReads(0),
                ..
            } => {
                self.engine.set(Engine::Idle);
                0
            }
            Engine::Running { bits, left } => {
                self.engine.set(Engine::Running {
                    bits,
                    left: match left {
                        Completion::AfterBusyReads(reads) => {
                            Completion::AfterBusyReads(reads.saturating_sub(1))
                        }
                        Completion::Never => Completion::Never,
                    },
                });
                bits
            }
        };
        if running != 0 || self.silenced(Flag::SyncIdle) {
            rest | running
        } else {
            rest | sync_ctrl::SYNC_DONE_MASK
        }
    }
}
