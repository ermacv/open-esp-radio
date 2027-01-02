//! The calibrations of the CPU's and of the memory's PLL, for the journal of register accesses: each
//! end's bit of their one word (`HP_SYS_CLKRST.ANA_PLL_CTRL0`), by the run's time since the
//! calibration began. What begins one is its user's to say ([`PllCalibration::begins`]): the CPU
//! PLL's is let run by its stop bit, the memory PLL's comes with its power.
//!
//! An end that came stands: the memory PLL's outlived its own stop, set and cleared
//! (HW_S31_MPLL_START_20261224); that the CPU PLL's does too is taken from it, and nothing reads it
//! then.

use core::cell::Cell;

use oer_portable_machine_model::{
    BlockWords, Read, RunInstant, Write, host_idle::HostIdle, offset,
};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::ana_pll_ctrl0;

use crate::regions::hp_sys_clkrst::REGION;

/// How long the memory PLL takes from its power to its calibration's end, rounded up: seen once, on one
/// board.
///
/// SOURCE: HW_S31_MPLL_START_20261224 (2 591 cycles at 320 MHz, 8.1 us).
pub const MEMORY_PLL_CALIBRATED: Duration = Duration::from_micros(9);

/// How long the CPU PLL takes from its calibration's start to its end, the longest seen on one board,
/// rounded up.
///
/// SOURCE: HW_S31_CPU_PLL_CALIBRATION_20261230 (470 cycles at 40 MHz, 11.8 us).
pub const CPU_PLL_CALIBRATED: Duration = Duration::from_micros(12);

/// One of the PLLs that calibrate by the word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Pll {
    Cpu,
    Memory,
    /// The 480 MHz one, let run by its stop bit as the CPU's.
    Baseband,
}

/// The calibration of one PLL.
#[derive(Debug)]
pub struct PllCalibration {
    pll: Pll,
    ends: HostIdle,
    /// When the last one began; none before the first.
    began: Cell<Option<RunInstant>>,
    /// How many of the next that begin never end.
    lost: Cell<u32>,
}

impl PllCalibration {
    /// `pll` with no calibration begun, one ending as `ends` says of a command.
    pub const fn new(pll: Pll, ends: HostIdle) -> Self {
        Self {
            pll,
            ends,
            began: Cell::new(None),
            lost: Cell::new(0),
        }
    }

    /// One begins at `now`.
    pub fn begins(&self, now: RunInstant) {
        let lost = self.lost.get();
        self.lost.set(lost.saturating_sub(1));
        self.began.set((lost == 0).then_some(now));
    }

    /// The next `times` that begin never end.
    pub fn loses(&self, times: u32) {
        self.lost.set(times);
    }

    /// Whether one was begun and has ended by `now`.
    pub fn is_ended(&self, now: RunInstant) -> bool {
        self.began
            .get()
            .is_some_and(|at| self.ends.idle(now, Some(at)))
    }

    /// Whether `write` is one of the PLLs' word that leaves this one's stop bit clear.
    pub fn lets_run(&self, write: &Write) -> bool {
        let stop = match self.pll {
            Pll::Cpu => ana_pll_ctrl0::REG_CPU_PLL_CAL_STOP_MASK,
            Pll::Memory => ana_pll_ctrl0::REG_MSPI_CAL_STOP_MASK,
            Pll::Baseband => ana_pll_ctrl0::REG_BBPLL_CAL_STOP_MASK,
        };
        (write.region, write.offset) == (REGION, offset!(ana_pll_ctrl0::OFFSET))
            && write.word & stop == 0
    }

    /// `read` comes: this PLL's end is put into `block`.
    pub fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        if (read.region, read.offset) != (REGION, offset!(ana_pll_ctrl0::OFFSET)) {
            return;
        }
        let end = match self.pll {
            Pll::Cpu => ana_pll_ctrl0::REG_CPU_PLL_CAL_END_MASK,
            Pll::Memory => ana_pll_ctrl0::REG_MSPI_CAL_END_MASK,
            Pll::Baseband => ana_pll_ctrl0::REG_BBPLL_CAL_END_MASK,
        };
        block.put(
            read.offset,
            end,
            if self.is_ended(read.now) { end } else { 0 },
        );
    }
}
