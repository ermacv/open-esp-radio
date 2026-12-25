//! What the chip's maker wrote into its eFuse, read from the words the
//! controller mirrors after a reset: the factory identity, the level of the 1.8 V
//! supply as it was measured, and the distance between the codes of the harts' and the
//! LP system's regulators. Each is a value of its own that names no
//! block it is written to.

use oer_portable_machine_mmio::{At, Placement};
pub use oer_soc_espressif_family_drivers_efuse::{FactoryMac, Interface, MacAddress};

use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_knowledge::{bias::BiasCode, supply::CodeDistance};
use oer_soc_espressif_esp32s31_pac::{
    efuse::{CoreFuses, Efuse, SupplyFuses},
    instances,
    ownership::{EfusePeripherals, SupplyFusesPeripherals},
};

#[cfg(test)]
mod tests;

/// The eFuse controller's read words of the factory MAC.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct EfuseRegisters<P: Placement = At<instances::Efuse>>(Efuse<P>);

impl EfuseRegisters {
    /// Own the root's eFuse partition.
    pub(crate) fn new(peripherals: EfusePeripherals) -> Self {
        Self(peripherals.efuse)
    }
}

/// The chip's factory identity, read once from eFuse.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FactoryIdentity {
    mac: FactoryMac,
}

impl FactoryIdentity {
    /// Read the factory MAC fields of block 1, which the controller mirrors
    /// after reset; reading needs no command, and the eFuse owner is not
    /// needed again.
    pub fn read<P: Placement>(efuse: EfuseRegisters<P>) -> Self {
        let low = efuse.0.read_rd_mac_sys0();
        let high = efuse.0.read_rd_mac_sys1();
        Self {
            mac: FactoryMac {
                mac_0: low.mac_0(),
                mac_1: high.mac_1(),
                mac_ext: high.mac_ext(),
            },
        }
    }

    /// The factory (universally administered) MAC address.
    pub const fn base_mac(self) -> MacAddress {
        self.mac.base_mac()
    }

    /// The MAC extension bits, as the PHY calibration identity records them.
    pub const fn mac_extension(self) -> u16 {
        self.mac.mac_extension()
    }

    /// The address `interface` uses.
    pub const fn address(self, interface: Interface) -> MacAddress {
        interface.address(self.base_mac())
    }
}

/// The eFuse controller's read word of the measured supply.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct SupplyFuseRegisters<P: Placement = At<instances::Efuse>>(SupplyFuses<P>);

impl SupplyFuseRegisters {
    /// Own the root's partition of the word.
    pub(crate) fn new(peripherals: SupplyFusesPeripherals) -> Self {
        Self(peripherals.supply_fuses)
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
    /// Own the root's partition of the words.
    pub(crate) const fn new(part: CoreFuses<P>) -> Self {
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

#[cfg(any(test, feature = "test-support"))]
impl<'a> CoreFuseRegisters<oer_portable_machine_mmio::Host<'a>> {
    /// The words over host memory from the instance's base.
    pub fn host(words: &'a mut [u32]) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {
        CoreFuses::host(words).map(Self)
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<'a> SupplyFuseRegisters<oer_portable_machine_mmio::Host<'a>> {
    /// The word over host memory from the instance's base.
    pub fn host(words: &'a mut [u32]) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {
        SupplyFuses::host(words).map(Self)
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<'a> EfuseRegisters<oer_portable_machine_mmio::Host<'a>> {
    /// The eFuse words over host memory from the instance's base.
    pub fn host(words: &'a mut [u32]) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {
        Efuse::host(words).map(Self)
    }
}
