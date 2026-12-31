//! The steps of the core-control words that wait or stand in an order: a hart's stall and run
//! with their confirmation, the boot's containment of the secondary harts, a secondary's release
//! into its entry, and what a fatal path does to the other hart.
//!
//! They are lent the words after the ownership or the fatal election succeeded: nothing here
//! elects, keeps a record or resets the chip.

use oer_portable_machine_mmio::Placement;
use oer_soc_espressif_family_contracts_platform::SecondaryEntry;

use crate::system::platform::{
    BOOT_HART, HARTS, Hart, SecondaryHart, core_control::CoreControlRegisters,
};

#[cfg(test)]
mod tests;

/// How often a status is read, at the most, before its request stands unconfirmed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Polls(u32);

impl Polls {
    /// `reads` completed reads.
    pub const fn new(reads: u32) -> Self {
        Self(reads)
    }
}

/// Completed stall-status reads per request. This counts reads, not elapsed
/// time: ESP-IDF stalls without waiting and waits unboundedly for a run. No
/// source states hardware latency, and a read that never completes is not
/// bounded by this budget. A hart in `wfi` is not reported within it, though it runs no
/// instruction and takes no interrupt from the request on
/// (SOURCE: `HW_S31_STALL_OF_A_HART_IN_WFI_20261229`).
pub const STALL_POLLS: Polls = Polls::new(10_000);

/// The hardware did not report what was requested within the reads given.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Unconfirmed;

/// How a secondary stands, sampled held first and stalled only if not held.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CoreState {
    Held,
    Stalled,
    Released,
}

/// What confirmed a peer stopped; this grants no peripheral takeover.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stopped {
    Held,
    Stalled,
}

/// What the hardware is to report of a hart.
#[derive(Clone, Copy)]
enum Reported {
    Stalled,
    Running,
}

impl<P: Placement, Q: Placement, R: Placement, S: Placement, T: Placement>
    CoreControlRegisters<P, Q, R, S, T>
{
    /// Hold every secondary hart, whatever stage left it running, with no entry for the ROM to hand
    /// it: the boot's first act on the harts.
    ///
    /// SOURCE: esp-hal 1f646c5 `soc/esp32s31/cpu_control.rs:6-96`.
    pub(crate) fn contain_secondaries(&mut self) {
        for hart in Hart::SECONDARIES {
            self.park(hart);
            self.clear_boot_address(hart);
        }
    }

    /// Request a secondary's stall, then gate its clocks and hold its reset.
    pub(crate) fn park(&mut self, hart: SecondaryHart) {
        self.request_stall(hart.hart());
        self.hold(hart);
    }

    /// Wait for exactly the requested status, with fences before sampling and
    /// after confirmation. A failure has no final fence.
    fn confirm(&self, hart: Hart, wanted: Reported, polls: Polls) -> Result<(), Unconfirmed> {
        self.order_accesses();
        for _ in 0..polls.0 {
            let is_reported = match wanted {
                Reported::Stalled => self.is_stalled(hart),
                Reported::Running => !self.is_stalled(hart),
            };
            if is_reported {
                self.order_accesses();
                return Ok(());
            }
        }
        Err(Unconfirmed)
    }

    /// Stall `hart` and wait for the hardware to report it, `polls` reads at the most.
    ///
    /// # Errors
    /// [`Unconfirmed`]: the request stands.
    pub(crate) fn stall(&mut self, hart: Hart, polls: Polls) -> Result<(), Unconfirmed> {
        self.request_stall(hart);
        self.confirm(hart, Reported::Stalled, polls)
    }

    /// Let `hart` run and wait for the hardware to report it no longer stalled, `polls` reads at
    /// the most.
    ///
    /// # Errors
    /// [`Unconfirmed`]: the request stands.
    pub(crate) fn run(&mut self, hart: Hart, polls: Polls) -> Result<(), Unconfirmed> {
        self.request_run(hart);
        self.confirm(hart, Reported::Running, polls)
    }

    /// How a secondary stands.
    pub(crate) fn state(&self, hart: SecondaryHart) -> CoreState {
        let hart = hart.hart();
        if self.held(hart) {
            CoreState::Held
        } else if self.is_stalled(hart) {
            CoreState::Stalled
        } else {
            CoreState::Released
        }
    }

    /// Stop every hart but `this`, in the order of their numbers, and confirm each; how each was
    /// found. `this` is neither sampled nor stalled.
    ///
    /// # Errors
    /// [`Unconfirmed`] at the first that the hardware does not report stalled.
    pub(crate) fn stop_others(
        &mut self,
        this: Hart,
        polls: Polls,
    ) -> Result<[Option<Stopped>; HARTS], Unconfirmed> {
        let mut stopped = [None; HARTS];
        for hart in Hart::ALL {
            if hart == this {
                continue;
            }
            let confirmation = if self.held(hart) {
                Stopped::Held
            } else {
                self.stall(hart, polls)?;
                Stopped::Stalled
            };
            *hart.at_mut(&mut stopped) = Some(confirmation);
        }
        Ok(stopped)
    }

    /// Clear every secondary ROM entry before any peer reset pulse. The owner
    /// issues the final fence and system reset.
    /// Every peer is pulsed; a secondary peer stays stalled, while the boot hart
    /// is let run again after its pulse: its stall request is a PMU word that the
    /// system reset keeps, and a stalled boot hart never boots again (stand run
    /// 20261031T183441Z: code 0x86 survived a system reset and held hart 0 at the
    /// ROM's first instructions). The boot hart restarts from its ROM vector.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2 `system_internal.c:61-100` (clear the secondary
    /// entry, pulse and stall the other core) and `:120-134` (on the second core:
    /// reset the first core, let it run, then reset).
    pub(crate) fn prepare_reset(&mut self, this: Hart) {
        self.clear_boot_addresses();
        for hart in Hart::ALL {
            if hart != this {
                self.reset_core(hart);
                if hart == BOOT_HART {
                    self.request_run(hart);
                } else {
                    self.request_stall(hart);
                }
            }
        }
    }

    /// Clear every secondary's ROM entry. A path without a valid hart selects no peer, and does
    /// this alone before the system's reset.
    pub(crate) fn clear_boot_addresses(&mut self) {
        for hart in Hart::SECONDARIES {
            self.clear_boot_address(hart);
        }
    }

    /// Release a held secondary hart into `entry`, in ESP-IDF's
    /// `start_other_core` order with the boot word last: request it to run and
    /// confirm it is not stalled within `polls` reads, open its CPU clock, then its
    /// CLIC clock, release its global reset, do what `after_reset` asks (what that reset takes
    /// down and the hart's first instruction needs), fence, write the boot word and fence.
    /// The ROM's `main` path on the hart then jumps to `entry`.
    ///
    /// SOURCE: ESP-IDF fff9895c `components/esp_system/port/cpu_start.c:308-348`
    /// (`start_other_core`: unstall, clocks and reset, then
    /// `ets_set_appcpu_boot_addr`) and
    /// `components/hal/esp32s31/include/hal/cpu_utility_ll.h:40-76` (stall code
    /// 0xFF and a stall-status wait; CPU clock, CLIC clock, then global reset
    /// release); HW_S31_HART1_ENTRY_20261031 ran this order on S31 rev0.
    ///
    /// # Errors
    ///
    /// [`Unconfirmed`] when the hart still reports stalled: no clock, reset or
    /// boot word was written.
    pub(crate) fn release_into(
        &mut self,
        hart: SecondaryHart,
        entry: SecondaryEntry,
        polls: Polls,
        after_reset: impl FnOnce(),
    ) -> Result<(), Unconfirmed> {
        self.run(hart.hart(), polls)?;
        self.enable_cpu_clock(hart);
        self.enable_clic_clock(hart);
        self.release_reset(hart);
        after_reset();
        self.order_accesses();
        self.set_boot_address(hart, entry);
        self.order_accesses();
        Ok(())
    }

    /// Clear a released hart's boot word and fence, so the ROM cannot hand the hart its entry
    /// a second time.
    pub(crate) fn retire_boot_address(&mut self, hart: SecondaryHart) {
        self.clear_boot_address(hart);
        self.order_accesses();
    }
}
