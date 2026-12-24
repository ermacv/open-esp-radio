//! The codes of the PSRAM supply's level that a chip carries in its eFuse.

use oer_portable_machine_mmio::{At, Placement};
use oer_soc_espressif_esp32s31_ip_pmu_block::PsramSupplyLevel;
use oer_soc_espressif_esp32s31_pac::{efuse::PsramSupplyFuses, instances};

/// The eFuse word of the PSRAM supply's calibration, read alone.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct SupplyFuses<P: Placement = At<instances::Efuse>>(PsramSupplyFuses<P>);

impl<P: Placement> SupplyFuses<P> {
    /// The word over its partition.
    pub const fn new(part: PsramSupplyFuses<P>) -> Self {
        Self(part)
    }

    /// The reference and the multiplier for 1.8 V, measured at the chip's making; both are
    /// zero in a chip whose maker measured none (HW_S31_SUPPLY_FUSES_20261224). The eFuse
    /// controller loads the word after a reset; reading needs no command.
    ///
    /// SOURCE: ESP-IDF b30ad8ba
    /// `components/soc/esp32s31/register/soc/efuse_struct.h:1025-1032`.
    pub fn psram_supply(&self) -> PsramSupplyLevel {
        let word = self.0.read_rd_sys_part1_data4();
        PsramSupplyLevel {
            dref: word.spi_ldo_1v_dref(),
            mul: word.spi_ldo_1v_mul(),
        }
    }
}
