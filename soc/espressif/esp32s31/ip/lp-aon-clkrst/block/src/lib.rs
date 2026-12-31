#![no_std]
#![forbid(unsafe_code)]

//! Five devices of `LP_AON_CLKRST`, each over its PAC partition:
//!
//! - the CPU PLL's divider pair ([`CpllDivider`], `LpAonClkrstCpll`): the
//!   word is handed over running; its owner compares and writes it;
//! - the memory PLL's feedback divider ([`MemoryPllDivider`],
//!   `LpAonClkrstMemoryPll`): the bootstrap writes it as it sets the PLL up;
//! - LP-fast's source selector ([`LpFastClock`], `LpAonRadioClock`): the
//!   bootstrap writes it once;
//! - the source of the RTC's slow clock ([`RtcSlowClock`]), the same partition in the program's stage:
//!   the radio reads it, and it has no write;
//! - why each hart last left reset ([`reset_cause`], `LpAonResetCause`): read alone.

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::{At, Placement};
use oer_portable_values_bounded::bits::U32;
use oer_portable_values_counter::Hertz;
/// The rates that the PLLs of this block multiply, the crystal's, as the register model has them.
pub use oer_soc_espressif_esp32s31_pac::clock_sources;
pub use oer_soc_espressif_esp32s31_pac::lp_aonclkrst::root_clk_conf::FastClkSel as LpFastSource;
use oer_soc_espressif_esp32s31_pac::{
    instances,
    lp_aonclkrst::{LpAonClkrstCpll, LpAonClkrstMemoryPll, LpAonRadioClock},
};

pub mod reset_cause;

/// The placement of the chip's own block.
pub type Placed = At<instances::LpAonClkrst>;

/// The place of the RTC watchdog (`ip/espressif/rtc-wdt`), whose slow clock this block selects and whose reset it has.
pub type WatchdogPlaced = At<instances::LpWdt>;

/// The CPU PLL's divider pair (`LP_AONCLKRST_CPLL_DIV`): its rate is the
/// 40 MHz XTAL times the feedback divider over the reference divider.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:410-453`
/// (feedback 8, reference 1 for 320 MHz) and
/// `components/soc/esp32s31/register/soc/lp_clkrst_reg.h` (`CPLL_DIV`: reset 15/2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CpllDividers {
    pub feedback: U32<8>,
    pub reference: U32<4>,
}

/// The CPU PLL's dividers for [`CPLL`], which the bootstrap sets: feedback 8 over reference 1. A reset
/// leaves 15 over 2, which is 300 MHz.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:422-440`
/// (`clk_ll_cpll_set_freq_mhz`: feedback 8, reference 1).
pub const CPLL_320: CpllDividers = CpllDividers {
    feedback: U32::constant::<8>(),
    reference: U32::constant::<1>(),
};

/// The rate that the CPU PLL runs at on [`CPLL_320`]: 320 MHz.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:448-453`
/// (`CLK_LL_PLL_320M_FREQ_MHZ`, the only CPLL rate, from the 40 MHz XTAL).
pub const CPLL: Hertz = const {
    match clock_sources::XTAL
        .get()
        .checked_mul(CPLL_320.feedback.get())
    {
        Some(scaled) => match (
            scaled.checked_rem(CPLL_320.reference.get()),
            scaled.checked_div(CPLL_320.reference.get()),
        ) {
            (Some(0), Some(rate)) => match Hertz::new(rate) {
                Some(rate) => rate,
                None => panic!("the CPU PLL runs"),
            },
            _ => panic!("the CPU PLL's rate is whole hertz"),
        },
        None => panic!("the scaled crystal fits a word"),
    }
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
            feedback: U32::field::<0>(divider.cpll_fb_div().into()),
            reference: divider.cpll_ref_div(),
        }
    }

    /// Write the pair in one read-modify-write.
    pub fn set_dividers(&mut self, dividers: CpllDividers) {
        self.part.modify_cpll_div(|w| {
            w.set_cpll_fb_div(dividers.feedback.to_u8())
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

/// What the RTC's slow clock is taken from.
///
/// SOURCE: ESP_IDF_4D59230D_S31_RTC_SLOW_CLOCK_SOURCE (`clk_ll_rtc_slow_get_src`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SlowSource {
    SlowOscillator,
    Crystal32Khz,
    /// A code that the vendor reports as invalid.
    Invalid,
}

/// The RTC's slow clock (`ROOT_CLK_CONF.SLOW_CLK_SEL`), whose source is read and not written: no code
/// of ours moves it, and a program may be entered with either.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct RtcSlowClock<P: Placement = At<instances::LpAonClkrst>> {
    part: LpAonRadioClock<P>,
}

impl<P: Placement> RtcSlowClock<P> {
    /// The device over its partition.
    pub const fn new(part: LpAonRadioClock<P>) -> Self {
        Self { part }
    }

    /// The source as it stands.
    pub fn source(&self) -> SlowSource {
        match self.part.read_root_clk_conf().slow_clk_sel().get() {
            0 => SlowSource::SlowOscillator,
            1 => SlowSource::Crystal32Khz,
            _ => SlowSource::Invalid,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::vec;

    use super::*;

    #[test]
    fn the_cpu_pll_s_rate_is_the_crystal_by_its_dividers() {
        assert_eq!(CPLL.get(), 320_000_000);
    }

    /// Bits 25:23, every other bit set or clear.
    #[test]
    fn the_slow_clock_s_source_is_its_field_and_a_third_code_is_none() {
        for (code, source) in [
            (0, SlowSource::SlowOscillator),
            (1, SlowSource::Crystal32Khz),
            (2, SlowSource::Invalid),
            (7, SlowSource::Invalid),
        ] {
            for beside in [0, !(0b111 << 23)] {
                let mut words = vec![beside | code << 23; instances::lp_aon_clkrst::SIZE / 4];
                let part = LpAonRadioClock::host(&mut words).expect("host memory holds it");
                assert_eq!(RtcSlowClock::new(part).source(), source);
            }
        }
    }

    #[test]
    fn the_pair_reads_back_each_divider_from_its_own_field() {
        let mut words = vec![0; instances::lp_aon_clkrst::SIZE / 4];
        let mut divider =
            CpllDivider::new(LpAonClkrstCpll::host(&mut words).expect("host memory holds it"));
        for pair in [
            CpllDividers {
                feedback: U32::constant::<8>(),
                reference: U32::constant::<1>(),
            },
            CpllDividers {
                feedback: U32::constant::<1>(),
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
