//! Which executor's context runs on a core: the executor that entered it
//! and the interrupt level it entered at.
//!
//! An executor runs its context at one level, the core's thread level. A hardware
//! interrupt that preempts it runs at a higher level
//! (the interrupt controller admits only a higher one), so it is never the
//! executor's context, though the executor stays entered beneath it. Only
//! code at the level the executor entered at runs as the executor.

use core::sync::atomic::{AtomicU16, Ordering};

use oer_portable_machine_riscv::clic::HartLevel;

use crate::SoftwareInterrupt;

/// The octet of the word below where no executor's context runs.
const NONE: u8 = u8::MAX;

/// One core's running executor: its software interrupt and the level it
/// entered at, in one word, so a preempting context reads both at once.
pub(crate) struct Running(AtomicU16);

impl Running {
    pub(crate) const fn new() -> Self {
        Self(AtomicU16::new(u16::from_le_bytes([NONE, 0])))
    }

    /// Run `poll` as executor `swi`'s context, which the core runs at
    /// interrupt level `level`, and restore the context it preempted.
    pub(crate) fn enter<R>(
        &self,
        swi: SoftwareInterrupt,
        level: HartLevel,
        poll: impl FnOnce() -> R,
    ) -> R {
        // ORDERING: Relaxed: only this core reads the word, and a context that
        // preempts this one restores it before this one runs again.
        let preempted = self.0.swap(
            u16::from_le_bytes([swi as u8, level.byte()]),
            Ordering::Relaxed,
        );
        let ran = poll();
        // ORDERING: Relaxed: as the swap above, the word is this core's alone.
        self.0.store(preempted, Ordering::Relaxed);
        ran
    }

    /// The executor whose context code at interrupt level `level` runs in:
    /// the one that entered at that level, or none for code that
    /// preempts it at a higher level, or that runs where none entered.
    pub(crate) fn at(&self, level: HartLevel) -> Option<SoftwareInterrupt> {
        // ORDERING: Relaxed: the word is this core's alone, written only by
        // `enter` on it, which a preempting context sees whole (one word).
        let [swi, entered] = self.0.load(Ordering::Relaxed).to_le_bytes();
        if entered == level.byte() {
            SoftwareInterrupt::from_index(swi)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests;
