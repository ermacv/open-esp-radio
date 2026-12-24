//! The chip's third core, held: its sleep in the PMU (`PmuLpCore`).
//!
//! No reset of the harts' system resets this core: not our software reset, not the
//! USB's. A program that an image before left on it runs on under the next one,
//! holds its pins and writes the retained memory, where the fault records and the
//! count of starts lie. So the bootstrap holds it, before it reads that memory.
//!
//! SOURCE: HW_S31_LP_CORE_RESETS_20261224.

use oer_portable_machine_mmio::Placement;
use oer_soc_espressif_esp32s31_pac::pmu::PmuLpCore;

use crate::Placed;

#[cfg(test)]
mod tests;

/// The third core, by its sleep.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct LpCore<P: Placement = Placed> {
    part: PmuLpCore<P>,
}

impl<P: Placement> LpCore<P> {
    /// The device over its partition.
    pub const fn new(part: PmuLpCore<P>) -> Self {
        Self { part }
    }

    /// Hold the core: a sleep stalls it and lays it in reset, its wake-up sources are
    /// none, and it is asked to sleep. Constants, whatever is found, also where it
    /// sleeps already. It still writes for some microseconds after the request: who
    /// reads its memory next lets them pass first. A program that set itself a source
    /// in that time would be woken by it; the vendor's library for that core has none
    /// that does.
    ///
    /// The order is the vendor's `ulp_lp_core_stop`. Two departures. The vendor makes no
    /// such store at a start, and sets the stall and the reset as it starts the core,
    /// not as it stops it: here nobody knows who started it. And the vendor first saves
    /// what woke the harts, since by its account the PMU clears that word with this
    /// core's request to sleep: here it is gone at every start, and no program of ours
    /// reads it.
    ///
    /// SOURCE: ESP_IDF_4D80C1B2_S31_LP_CORE_STOP; HW_S31_LP_CORE_RESETS_20261224 (the
    /// writes after the request). The other fields of the word are its reset's
    /// (`pmu_reg.h`: the stall's flag is told and the wait's is not, the stall is waited
    /// for 255 cycles, no interrupt passes a sleep).
    pub fn hold(&mut self) {
        self.part.modify_lp_cpu_pwr0(|w| {
            w.clear_lp_cpu_force_stall()
                .clear_lp_cpu_slp_waiti_flag_en()
                .set_lp_cpu_slp_stall_flag_en()
                .set_lp_cpu_slp_stall_wait(255)
                .set_lp_cpu_slp_stall_en()
                .set_lp_cpu_slp_reset_en()
                .clear_lp_cpu_slp_bypass_intr_en();
        });
        self.part.modify_lp_cpu_pwr2(|w| {
            w.set_lp_cpu_wakeup_en(0);
        });
        self.part.trigger_lp_cpu_pwr1_lp_cpu_sleep_req();
    }
}
