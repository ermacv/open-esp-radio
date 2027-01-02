#![no_std]
#![forbid(unsafe_code)]

//! What the bus monitor, `BUS_MONITOR`, keeps of each hart over a reset: the recorder of its
//! program counter, and the two exceptions of its lock-up.
//!
//! **The counters** are the ROM's to take: at each start it reads what the recorders had, keeps
//! it in its memory for the bootstrap and has them go on. So this block switches them on, and
//! what a start before had is not its to read. While a hart runs its recorder shows where:
//! [`Counters`], by which one hart sees the other.
//!
//! **A lock-up** is an exception inside the handler of another. The hart stands on the later
//! one, and the block keeps both. A reset of the harts' system leaves the record and so does
//! the block's own reset: until the RTC's domain is reset or the supply goes, each start finds
//! the last lock-up, however long ago. Its reader has to tell an old one from this end's: where
//! the hart's counter at its reset is the later exception's address, it stood there locked.
//!
//! **A debugger** ([`Debugger`]) is seen here too: whether each hart's debug module is active.
//!
//! **No reset at its take**, therefore, as the block's other users would expect: the pulse
//! clears its enables alone, and what is kept is what it is taken for. Its known state is
//! written by [`BusMonitor::record`], a constant.
//!
//! The block's gate is the clocks' keeper's (`BusMonitorClock` of `ip/hp-sys-clkrst`).
//!
//! SOURCE: the register evidence `ESP_IDF_4D80C1B2_S31_BUS_MONITOR_LOCKUP`,
//! `ESP_IDF_4D59230D_S31_BUS_MONITOR_RECORD`, `HW_S31_LOCKUP_RECORD_20261224` and
//! `HW_S31_RUNNING_COUNTER_20261227`.

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::Index;

/// The registers and the divisions, rendered from the unit's facts.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "generated, for good: the value form of a one-bit field (`assign_`) takes the bit's value, one fact and not a choice of behaviour; a literal has the pair without an argument"
)]
pub mod registers {
    include!(concat!(env!("OUT_DIR"), "/registers.rs"));
}

use registers::{Cores, DebugStatus};

/// One of the two cores that the block watches: a chip's hart by its index.
pub type Core = Index<{ registers::core_rcd_en::COUNT }>;

#[cfg(test)]
mod tests;

/// One exception of a lock-up.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Exception {
    /// `mcause`'s exception code (RISC-V Privileged ISA).
    pub cause: u32,
    /// `mtval`.
    pub value: u32,
    /// The address of the instruction it came at.
    pub address: u32,
}

/// The two exceptions of a hart's last lock-up; all zero where it had none since the RTC's
/// domain was reset.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lockup {
    pub first: Exception,
    /// The one inside the first one's handler, on which the hart stands.
    pub later: Exception,
}

impl Lockup {
    /// What `words` keep of `hart`'s.
    pub fn held<P: Placement>(words: &Cores<P>, hart: Core) -> Self {
        Self {
            first: Exception {
                cause: words
                    .read_core_trace_lockup_cause_1(hart)
                    .core_trace_lockup_recording_cause_1()
                    .get(),
                value: words
                    .read_core_trace_lockup_tval_1(hart)
                    .core_trace_lockup_recording_tval_1(),
                address: words
                    .read_core_trace_lockup_iaddr_1(hart)
                    .core_trace_lockup_recording_iaddr_1(),
            },
            later: Exception {
                cause: words
                    .read_core_trace_lockup_cause_0(hart)
                    .core_trace_lockup_recording_cause_0()
                    .get(),
                value: words
                    .read_core_trace_lockup_tval_0(hart)
                    .core_trace_lockup_recording_tval_0(),
                address: words
                    .read_core_trace_lockup_iaddr_0(hart)
                    .core_trace_lockup_recording_iaddr_0(),
            },
        }
    }
}

/// The block's switches of both harts.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct BusMonitor<P: Placement> {
    words: Cores<P>,
}

impl<P: Placement> BusMonitor<P> {
    /// The device over its part, untouched.
    pub const fn new(words: Cores<P>) -> Self {
        Self { words }
    }

    /// What the block keeps of `hart`'s last lock-up.
    pub fn lockup(&self, hart: Core) -> Lockup {
        Lockup::held(&self.words, hart)
    }

    /// Have `hart`'s program counter recorded, and the exceptions of its lock-up. A hart's own
    /// reset takes its recorder down, so a hart that is started is asked for after its last
    /// reset. It is on for as long as the hart runs: what it keeps is for the next start.
    pub fn record(&mut self, hart: Core) {
        self.words.modify_core_montr_ena(hart, |word| {
            word.set_core_trace_lockup_ena();
        });
        self.words.modify_core_rcd_en(hart, |word| {
            word.set_core_rcd_pdebugen().set_core_rcd_recorden();
        });
    }
}

/// Where each hart is while it runs, as its recorder shows it.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Counters<P: Placement> {
    words: registers::Counters<P>,
}

impl<P: Placement> Counters<P> {
    /// The device over its part.
    pub const fn new(words: registers::Counters<P>) -> Self {
        Self { words }
    }

    /// The program counter of `hart`, once it is recorded ([`BusMonitor::record`]). A read
    /// disturbs nothing of it.
    pub fn of(&self, hart: Core) -> u32 {
        self.words.read_core_rcd_pdebugpc(hart).core_rcd_pdebugpc()
    }
}

/// Whether a debugger is at each hart. Its words have no writable field, and every context reads
/// them.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Debugger<P: Placement>(DebugStatus<P>);

impl<P: Placement> Debugger<P> {
    /// The device over its part.
    pub const fn new(words: DebugStatus<P>) -> Self {
        Self(words)
    }

    /// Whether `hart`'s debug module is active.
    ///
    /// SOURCE: esp-hal 1f646c5 `esp-hal/src/debugger.rs`
    /// (`debugger_connected`: `ASSIST_DEBUG` core 0's
    /// `DEBUG_MODULE_ACTIVE`) and ESP-IDF 4d59230d
    /// `components/soc/esp32s31/include/soc/assist_debug_reg.h:11-14`.
    #[inline(always)]
    pub fn attached(&self, hart: Core) -> bool {
        self.0.read_core_debug_mode(hart).core_debug_module_active()
    }
}
