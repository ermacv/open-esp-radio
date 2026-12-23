//! The radio's power words as the bootstrap leaves them to a program: what a
//! reset kept of the program before is put at its power-on value, so that a
//! program that leaves the radio off runs without it.
//!
//! The software reset keeps the PMU's words, the watchdog's does not
//! (`HW_S31_WARM_RESETS_PMU_20261128`): after a reset with RF open the sixteen
//! RF circuits stay powered, and no other step of a start writes their word. The
//! vendor makes no such store at its start.

use oer_portable_machine_mmio::{At, Placement};
use oer_soc_espressif_esp32s31_pac::{instances, pmu::PmuRadio};

/// The PMU's radio words, the bootstrap's to put at rest.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct RadioPower<P: Placement = At<instances::Pmu>> {
    pmu: PmuRadio<P>,
}

impl<P: Placement> RadioPower<P> {
    /// Own the PMU's radio words.
    pub(crate) const fn new(pmu: PmuRadio<P>) -> Self {
        Self { pmu }
    }

    /// Switch the RF circuits off: `RF_PWC` at its power-on value, 0. One word
    /// read and written, whatever it held; no wait.
    ///
    /// SOURCE: the register model (`pmu.toml`, `RF_PWC`, reset 0);
    /// `HW_S31_RADIO_POWER_ON_WORDS_20261128`, 0 after a power cycle;
    /// `HW_S31_WARM_RESETS_PMU_20261128`, 0xffff0000 kept by three of three
    /// software resets.
    pub fn rest(&mut self) {
        crate::radio::modem::ops::power_off_rf_circuits(&mut self.pmu);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_soc_espressif_esp32s31_pac::pmu::rf_pwc;

    /// Whatever a reset kept, the RF circuits' word alone is written, at its
    /// power-on value.
    #[test]
    fn the_rf_circuits_are_off_and_no_other_word_of_the_radio_s_is_written() {
        // Every bit a field of the word names, and none.
        for kept in [0xffff_0000_u32, 0] {
            let mut words = std::vec![kept; instances::pmu::SIZE / 4];
            RadioPower::new(PmuRadio::host(&mut words).expect("host memory holds it")).rest();
            for (at, word) in words.into_iter().enumerate() {
                let expected = if at * 4 == rf_pwc::OFFSET { 0 } else { kept };
                assert_eq!(word, expected, "word {:#x}", at * 4);
            }
        }
    }
}
