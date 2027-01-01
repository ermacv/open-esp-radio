//! What hart 0 did in a window, in an image of the `cpu-load` class: its work by who ran it, its wait, and what its
//! fetches and its data waited for behind the L1 cache.

use oer_portable_machine_riscv::OnHart;
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_hal::peripherals::cache::{Bus, CacheCounters};
pub use oer_soc_espressif_esp32s31_hal::peripherals::cache::{DataBus, InstructionBus};
use oer_soc_espressif_family_platform_executor::account::{HartAccount, account_of};
pub use oer_soc_espressif_family_platform_executor::account::{Spent, Work};
use oer_soc_espressif_family_platform_executor::idle_of;

/// The account's one reader, a task of the hart, with the cache's counters, which run from a window's beginning.
pub struct HartWindow {
    hart: OnHart<0>,
    cache: CacheCounters,
    begun: (HartAccount, Duration),
}

/// What the hart did from a window's beginning until the read.
#[derive(Clone, Copy, Debug)]
pub struct HartSpent {
    /// All that its two counters counted.
    pub all: Work,
    /// Of it the data's level, without the handlers that came over it, and those handlers.
    pub level: Spent,
    pub handlers: Spent,
    /// How long it waited for an interrupt.
    pub idle: Duration,
    pub code: InstructionBus,
    pub data: DataBus,
}

impl HartWindow {
    /// The windows of `hart`: the first begins with this call.
    pub fn over(hart: OnHart<0>, cache: CacheCounters) -> Self {
        let mut window = Self {
            begun: read(&hart),
            hart,
            cache,
        };
        window.begins();
        window
    }

    /// A window begins.
    pub fn begins(&mut self) {
        self.cache.start(
            Bus::Ibus0
                .set()
                .union(Bus::Dbus0.set())
                .union(Bus::Ibus1.set())
                .union(Bus::Dbus1.set()),
        );
        self.begun = read(&self.hart);
    }

    /// MEASURE (764/10): hart 1's buses in the same window.
    pub fn of_hart_1(&self) -> (InstructionBus, DataBus) {
        let cache = self.cache.snapshot();
        (cache.ibus1, cache.dbus1)
    }

    /// What the hart did since the window began. The cache's counters hold some 13 s of a hart that waits for nothing
    /// else, and say so where they held less.
    pub fn spent(&self) -> HartSpent {
        let (now, idle) = read(&self.hart);
        let cache = self.cache.snapshot();
        let (begun, idle_then) = self.begun;
        HartSpent {
            all: now.all.since(begun.all),
            level: now.level.since(begun.level),
            handlers: now.handlers.since(begun.handlers),
            idle: idle.saturating_sub(idle_then),
            code: cache.ibus0,
            data: cache.dbus0,
        }
    }
}

fn read(hart: &OnHart<0>) -> (HartAccount, Duration) {
    let idle = idle_of(hart).map_or(Duration::ZERO, |account| account.idle);
    (account_of(hart), idle)
}
