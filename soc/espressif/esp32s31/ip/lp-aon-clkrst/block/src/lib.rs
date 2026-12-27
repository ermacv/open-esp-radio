#![no_std]
#![forbid(unsafe_code)]

//! Four devices of `LP_AON_CLKRST`, each over its PAC partition:
//!
//! - the CPU PLL's divider pair ([`CpllDivider`], `LpAonClkrstCpll`): the
//!   word is handed over running; its owner compares and writes it;
//! - the memory PLL's feedback divider ([`MemoryPllDivider`],
//!   `LpAonClkrstMemoryPll`): the bootstrap writes it as it sets the PLL up;
//! - LP-fast's source selector ([`LpFastClock`], `LpAonRadioClock`): the
//!   bootstrap writes it once; the runtime's PHY holds the same partition
//!   through its own root and reads it alone;
//! - why each hart last left reset ([`reset_cause`], `LpAonResetCause`): read alone.

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::{At, Placement};
use oer_portable_values_bounded::bits::U32;
use oer_portable_values_counter::Hertz;
pub use oer_soc_espressif_esp32s31_pac::lp_aonclkrst::root_clk_conf::FastClkSel as LpFastSource;
use oer_soc_espressif_esp32s31_pac::{
    instances,
    lp_aonclkrst::{LpAonClkrstCpll, LpAonClkrstMemoryPll, LpAonRadioClock},
};

pub mod reset_cause;

/// The placement of the chip's own block.
pub type Placed = At<instances::LpAonClkrst>;

/// The CPU PLL's divider pair (`LP_AONCLKRST_CPLL_DIV`): its rate is the
/// 40 MHz XTAL times the feedback divider over the reference divider.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:410-453`
/// (feedback 8, reference 1 for 320 MHz) and
/// `components/soc/esp32s31/register/soc/lp_clkrst_reg.h` (`CPLL_DIV`: reset 15/2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CpllDividers {
    pub feedback: u8,
    pub reference: U32<4>,
}

/// The CPU PLL's rate.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:448-453`
/// (`CLK_LL_PLL_320M_FREQ_MHZ`, the only CPLL rate, from the 40 MHz XTAL).
pub const CPLL: Hertz = Hertz::constant::<320_000_000>();

/// The CPU PLL's dividers for [`CPLL`]: feedback 8 over reference 1.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:422-440`
/// (`clk_ll_cpll_set_freq_mhz`: feedback 8, reference 1).
pub const CPLL_320: CpllDividers = CpllDividers {
    feedback: 8,
    reference: U32::constant::<1>(),
};

/// The CPU PLL's divider word.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct CpllDivider<P: Placement = At<instances::LpAonClkrst>> {
    part: LpAonClkrstCpll<P>,
}

impl<P: Placement> CpllDivider<P> {
    /// The device over its partition.
    pub const fn new(part: LpAonClkrstCpll<P>) -> Self {
        Self { part }
    }

    /// The pair as it reads now.
    pub fn dividers(&self) -> CpllDividers {
        let divider = self.part.read_cpll_div();
        CpllDividers {
            feedback: divider.cpll_fb_div(),
            reference: divider.cpll_ref_div(),
        }
    }

    /// Write the pair in one read-modify-write.
    pub fn set_dividers(&mut self, dividers: CpllDividers) {
        self.part.modify_cpll_div(|w| {
            w.set_cpll_fb_div(dividers.feedback)
                .set_cpll_ref_div(dividers.reference);
        });
    }
}

/// The memory PLL's divider word (`LP_AONCLKRST_MSPI_DIV`): its rate is the 40 MHz
/// crystal times the feedback code and one over the reference code and one. The
/// reference keeps its reset, 1.
///
/// SOURCE: ESP-IDF b30ad8ba
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:496-501`
/// (`clk_ll_mpll_get_freq_mhz`); the reset: HW_S31_MPLL_START_20261224.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct MemoryPllDivider<P: Placement = At<instances::LpAonClkrst>> {
    part: LpAonClkrstMemoryPll<P>,
}

impl<P: Placement> MemoryPllDivider<P> {
    /// The device over its partition.
    pub const fn new(part: LpAonClkrstMemoryPll<P>) -> Self {
        Self { part }
    }

    /// Write the feedback divider's code, every other field of the word kept.
    pub fn set_feedback(&mut self, code: U32<5>) {
        self.part.modify_mspi_div(|w| {
            w.set_mspi_fb_div(code);
        });
    }
}

/// LP-fast's source selector (`ROOT_CLK_CONF.FAST_CLK_SEL`).
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct LpFastClock<P: Placement = At<instances::LpAonClkrst>> {
    part: LpAonRadioClock<P>,
}

impl<P: Placement> LpFastClock<P> {
    /// The device over its partition.
    pub const fn new(part: LpAonRadioClock<P>) -> Self {
        Self { part }
    }

    /// Select `source` in one read-modify-write. The switch takes effect
    /// after a settle, which is the caller's.
    pub fn select(&mut self, source: LpFastSource) {
        self.part.modify_root_clk_conf(|w| {
            w.set_fast_clk_sel(source);
        });
    }
}

#[cfg(test)]
mod tests {
    use std::vec;

    use super::*;

    #[test]
    fn the_pair_reads_back_each_divider_from_its_own_field() {
        let mut words = vec![0; instances::lp_aon_clkrst::SIZE / 4];
        let mut divider =
            CpllDivider::new(LpAonClkrstCpll::host(&mut words).expect("host memory holds it"));
        for pair in [
            CpllDividers {
                feedback: 8,
                reference: U32::constant::<1>(),
            },
            CpllDividers {
                feedback: 1,
                reference: U32::constant::<8>(),
            },
        ] {
            divider.set_dividers(pair);
            assert_eq!(divider.dividers(), pair);
        }
    }

    #[test]
    fn the_memory_pll_s_feedback_is_written_and_every_other_field_kept() {
        for fill in [0, u32::MAX] {
            let mut words = vec![fill; instances::lp_aon_clkrst::SIZE / 4];
            let before = words.clone();
            MemoryPllDivider::new(
                LpAonClkrstMemoryPll::host(&mut words).expect("host memory holds it"),
            )
            .set_feedback(U32::constant::<9>());
            let word = LpAonClkrstMemoryPll::host(&mut words)
                .expect("host memory holds it")
                .read_mspi_div();
            assert_eq!(word.mspi_fb_div(), U32::constant::<9>());
            assert_eq!(
                word.mspi_ref_div().get() != 0,
                fill != 0,
                "a neighbour is kept"
            );
            let changed = words.iter().zip(&before).filter(|(now, was)| now != was);
            assert_eq!(changed.count(), 1, "one word written");
        }
    }

    #[test]
    fn the_source_is_selected_and_every_other_bit_kept() {
        for fill in [0, u32::MAX] {
            let mut words = vec![fill; instances::lp_aon_clkrst::SIZE / 4];
            let before = words.clone();
            LpFastClock::new(LpAonRadioClock::host(&mut words).expect("host memory holds it"))
                .select(LpFastSource::Xtal);
            let word = LpAonRadioClock::host(&mut words)
                .expect("host memory holds it")
                .read_root_clk_conf();
            assert_eq!(word.fast_clk_sel_variant(), Some(LpFastSource::Xtal));
            assert_eq!(word.pll80m_clk_force_on(), fill != 0, "a neighbour is kept");
            let changed = words.iter().zip(&before).filter(|(now, was)| now != was);
            assert_eq!(changed.count(), 1, "one word written");
        }
    }
}
