#![no_std]
#![forbid(unsafe_code)]

//! What the chip's maker wrote into its eFuse, read from the words the
//! controller mirrors after a reset: the factory address, the level of the 1.8 V
//! supply as it was measured, and the distance between the codes of the harts' and the
//! LP system's regulators. Each is a value of its own that names no
//! block it is written to. A read needs no command and no wait.

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::{At, Placement};
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_knowledge::{bias::BiasCode, supply::CodeDistance};
use oer_soc_espressif_esp32s31_pac::{
    efuse::{CoreFuses, Efuse, SupplyFuses},
    instances,
};

#[cfg(test)]
mod tests;

/// The eFuse controller's read words of the factory address.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct AddressFuseRegisters<P: Placement = At<instances::Efuse>>(Efuse<P>);

impl<P: Placement> AddressFuseRegisters<P> {
    /// The words over their part.
    pub const fn new(part: Efuse<P>) -> Self {
        Self(part)
    }

    /// The six octets of the chip's factory address as they are burnt, the first one sent
    /// first. What they are an address of, and whether they are one, is their reader's.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/soc/esp32s31/register/soc/efuse_reg.h:1239-1268`:
    /// `RD_MAC_SYS0` bits 31:0 are the low 32 bits of the MAC (`MAC_0`),
    /// `RD_MAC_SYS1` bits 15:0 its high 16 bits (`MAC_1`).
    /// `components/efuse/esp32s31/esp_efuse_table.c:818-825`
    /// lists the six `MAC_FACTORY` octets from block-1 bit 40 down to bit 0, so
    /// the first octet is the high byte of `MAC_1` and the last the low byte of
    /// `MAC_0`.
    pub fn factory_address(&self) -> [u8; 6] {
        let [c, d, e, f] = self.0.read_rd_mac_sys0().mac_0().to_be_bytes();
        let [a, b] = self.0.read_rd_mac_sys1().mac_1().to_be_bytes();
        [a, b, c, d, e, f]
    }
}

/// The eFuse controller's read word of the measured supply.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct SupplyFuseRegisters<P: Placement = At<instances::Efuse>>(SupplyFuses<P>);

impl<P: Placement> SupplyFuseRegisters<P> {
    /// The word over its part.
    pub const fn new(part: SupplyFuses<P>) -> Self {
        Self(part)
    }
}

/// The level that gave 1.8 V on this chip as its maker measured it: a reference's code and
/// a multiplier's, as they are burnt. A code that was not burnt is zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MeasuredSupply {
    /// The reference's code.
    pub reference: U32<4>,
    /// The multiplier's code.
    pub multiplier: U32<3>,
}

impl<P: Placement> SupplyFuseRegisters<P> {
    /// The measured level, or none: a chip that was not measured reads zero in both codes
    /// (HW_S31_SUPPLY_FUSES_20261224). A pair with one zero is given as it is; the vendor
    /// takes a pair where neither is zero, and whether to take it is the reader's.
    ///
    /// SOURCE: ESP-IDF b30ad8ba
    /// `components/esp_hal_pmu/esp32s31/include/hal/ldo_ll.h` (`ldo_ll_voltage_to_dref_mul`),
    /// `components/soc/esp32s31/register/soc/efuse_struct.h:1025-1032` (the fields).
    pub fn measured(&self) -> Option<MeasuredSupply> {
        let word = self.0.read_rd_sys_part1_data4();
        let (reference, multiplier) = (word.spi_ldo_1v_dref(), word.spi_ldo_1v_mul());
        (reference.get() != 0 || multiplier.get() != 0).then_some(MeasuredSupply {
            reference,
            multiplier,
        })
    }
}

/// The eFuse controller's read words of the regulators' calibration.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct CoreFuseRegisters<P: Placement = At<instances::Efuse>>(CoreFuses<P>);

impl<P: Placement> CoreFuseRegisters<P> {
    /// The words over their part.
    pub const fn new(part: CoreFuses<P>) -> Self {
        Self(part)
    }

    /// The distance between the two regulators' codes as the chip's maker measured it, or
    /// none: the calibration block of a chip that nobody calibrated has version 0.0.
    ///
    /// SOURCE: ESP_IDF_B30AD8BA_S31_PVT_LOOP (`get_lp_hp_gap`, `efuse_hal_blk_version`: a
    /// version of 1 or more has it; bit 4 of the field is the sign);
    /// HW_S31_SUPPLY_FUSES_20261224 (s31-a has version 0.0, s31-b and s31-c 0.1).
    pub fn code_distance(&self) -> Option<CodeDistance> {
        let version = self.0.read_rd_mac_sys3();
        if version.blk_version_major().get() == 0 && version.blk_version_minor().get() == 0 {
            return None;
        }
        let (codes, sign) = self
            .0
            .read_rd_mac_sys5()
            .lp_hp_dbias_vol_gap()
            .split::<4, 1>();
        Some(if sign.get() == 0 {
            CodeDistance::Plus(codes)
        } else {
            CodeDistance::Minus(codes)
        })
    }

    /// The bias reference's code as the chip's maker measured it, or none: a calibration
    /// block of version 1 to 4 has it.
    ///
    /// **A departure.** A block of such a version whose code is zero gives none: nobody
    /// burned one, and a reference forced to zero would leave the chip without its voltages.
    ///
    /// SOURCE: ESP_IDF_B30AD8BA_S31_OCODE; HW_S31_BIAS_REFERENCE_20261225 (s31-a has none,
    /// s31-b 75, s31-c 79).
    pub fn bias_code(&self) -> Option<BiasCode> {
        let version = self.0.read_rd_mac_sys3();
        let (major, minor) = (
            version.blk_version_major().get(),
            version.blk_version_minor().get(),
        );
        match (major, minor, self.0.read_rd_mac_sys4().ocode()) {
            (_, _, 0) => None,
            (0, 1..=4, code) => Some(BiasCode::new(code)),
            _ => None,
        }
    }
}
