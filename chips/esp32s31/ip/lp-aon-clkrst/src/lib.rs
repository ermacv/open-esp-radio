#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::disallowed_types,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

//! The CPU PLL's divider pair of `LP_AON_CLKRST`: one device,
//! [`CpllDivider`], over the PAC's `LpAonClkrstCpll` partition. The word
//! is handed over running; its owner compares and writes it.

#[cfg(test)]
extern crate std;

use oer_chips_esp32s31_pac::{instances, lp_aonclkrst::LpAonClkrstCpll};
use oer_portable_bounded::bits::U32;
use oer_portable_mmio::{Fixed, Placement};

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

/// The CPU PLL's divider word.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct CpllDivider<P: Placement = Fixed<{ instances::lp_aon_clkrst::BASE }>> {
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
}
