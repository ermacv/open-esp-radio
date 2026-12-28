//! Non-blocking ESP32-S31 PHY-I2C command encoding and RC-calibration plan.
//!
//! The rev0 ROM PHY-I2C leaves busy-wait on bit 25 of the host command
//! register. This module deliberately does not reproduce those loops. It
//! separates command publication from completion observation so an outer
//! Rust async owner can arrange a wakeup and inspect the register once.
//!
//! Reference: qualified ESP32-S31 rev0 ROM image.
//! The relevant complete ROM bodies are `phy_chip_i2c_readReg_org` at
//! `0x2f82_9ffa`, `phy_chip_i2c_writeReg` at `0x2f82_a30e`, and
//! `phy_get_rc_dout` at `0x2f82_61ac`. ESP32-S31 `libphy.a[phy_i2c.o]`
//! supplies the target-specific host configuration and read-mask callbacks
//! installed around those ROM leaves. Neither oracle is linked into the
//! firmware.

use oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess;

use oer_soc_espressif_esp32s31_hal::radio::phy::i2c as hal_phy_i2c;
pub(crate) use oer_soc_espressif_esp32s31_hal::radio::phy::i2c::{Address, Field, analog_i2c};

#[cfg(test)]
mod journal_tests;
mod procedure;
mod profile;
pub(crate) use profile::StageTwoPair;

pub use procedure::{RcCalibration, RcResult, SdmStability, open_i2c_power, open_i2c_xpd};
pub(crate) use procedure::{
    adc_rate, filter_dcap, i2c_configuration, i2c_init1, rc_calibration, read_charge_pump,
    read_sar2_initial_code, rfpll_charge_pump,
};

/// The SDM sample's value once the analog supply has settled.
///
/// SOURCE: rev0 ROM `phy_wait_i2c_sdm_stable` samples the byte until it
/// reads `0x5b`.
pub const PHY_I2C_SDM_STABLE_VALUE: u8 = 0x5b;

/// Program the complete PHY-I2C command RAM from Rust-owned cold state.
///
/// The shared-PHY capability is borrowed from the active protocol lifecycle,
/// making exclusive ownership explicit for the complete finite 45-store
/// transaction without depending on a Wi-Fi radio owner.
///
/// Basis: complete
/// `libphy.a[phy_i2c.o]::phy_i2c_master_cmd_mem_init`; destinations come from
/// the SVD-generated 45-element command-RAM array.
pub fn configure_i2c_master_command_memory(
    registers: &mut impl SharedPhyAccess,
    parameter: PhyRfInitParameterSnapshot,
) {
    hal_phy_i2c::configure_command_memory(registers, parameter.pac_command_memory_inputs());
}

/// The retained wake's 22 parallel pairs (`phy_i2c_init2`), one transaction
/// of the analog bus (`analog_bus::write_parallel_pairs`): two polls a pair
/// (each host's completion), 44 in all, an observation settle each, so its
/// longest stretch is 880 µs of polls and its accesses.
///
/// # Errors
///
/// A wait ran out: the record keeps the byte of the host it waited for and
/// `site`; the normal host map is restored.
pub(crate) fn configure_i2c_initialization_stage_two<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    parameter: PhyRfInitParameterSnapshot,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<(), crate::fault::PhyFault> {
    oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::write_parallel_pairs(
        oer_soc_espressif_esp32s31_hal::radio::phy::registers::analog_master(registers),
        StageTwoPair::every().map(|index| parameter.initialization_stage_two_pair(index)),
        crate::wait::poll::observed(counter, crate::wait::Polled::BusCommand),
    )
    .map_err(|fault| bus_fault(record, site, fault.address))
}

/// Execute the finite register prefix which precedes the vendor
/// `ets_delay_us(100)` call in `phy_open_i2c_xpd_new(true)`.
///
/// This leaf deliberately stops before the delay. Basis: complete pinned `libphy.a[phy_reg.o]`
/// sequence at offsets `0x2e..0x4e`.
///
/// The vendor releases the tie of the baseband's analog bus here too. It is a write trigger, so its
/// release writes nothing.
// REDUNDANT: the vendor's read of `IMM_HP_CK_POWER_0` and its write of
// the word with bit 28 zero, at each release and each set
// (`phy_open_i2c_xpd_new`, `phy_xpd_rf_new`), which this code does not
// repeat. HW_S31_PMU_TIE_BB_I2C_READS_ZERO_20261212: the word read zero
// after a write of bit 28 and after the vendor's clearing write. Not
// known: whether a write of zero in bit 28 acts on the tie it drives;
// no observable of the tie was read, so the release stays a write of
// nothing, as the trigger class gives it. The owner's word, 2026-12-13:
// the departure is accepted.
pub fn configure_open_i2c_pre_delay(registers: &mut impl SharedPhyAccess) {
    oer_soc_espressif_esp32s31_hal::radio::phy::radio_supply(registers).cut_rf_circuits();
}

/// Execute the finite common register suffix of `phy_open_i2c_xpd_new`.
///
/// Basis: complete pinned `libphy.a[phy_reg.o]::phy_open_i2c_xpd_new`,
/// whose reads and writes of the peripheral (SAR) analog I2C's power and
/// reset this does not make: that word is the temperature sensor's
/// device's, powered by its owner before a registration (the owner's word,
/// 2026-12-14; its pair is `cargo vendor-run pair
/// open-i2c-xpd`).
pub fn configure_open_i2c_power(registers: &mut impl SharedPhyAccess) {
    let supply = oer_soc_espressif_esp32s31_hal::radio::phy::radio_supply(registers);
    supply.power_rf_circuits();
    supply.tie_baseband_i2c();
}

/// A field the PHY writes on its routed byte, and the value written.
pub(crate) type FieldValue = oer_portable_bus_byte_registers::FieldValue<
    oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::Request,
>;

/// `phy_i2c_writeReg_Mask`: the bus's field write, one transaction of two
/// commands, every other lane of the byte kept; its three polls (the read's
/// completion, the write's idle host and completion) an observation settle
/// each, so its longest stretch is 60 µs of polls and its accesses. Each value is a const item (`routed!`).
///
/// # Errors
///
/// A wait ran out: the record keeps the byte it stopped at and `site`.
pub(crate) fn write_field<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    value: FieldValue,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<(), crate::fault::PhyFault> {
    oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::write_field(
        oer_soc_espressif_esp32s31_hal::radio::phy::registers::analog_master(registers),
        value,
        crate::wait::poll::observed(counter, crate::wait::Polled::BusCommand),
    )
    .map_err(|fault| bus_fault(record, site, fault.address))
}

/// A byte the PHY reads or writes on the analog bus, routed (`routed_byte!`).
pub(crate) type Byte = oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::Request;

/// A field the PHY reads on its routed byte (`routed_field!`), whose values
/// are `V`: a code, or its field's dictionary.
pub(crate) type RoutedField<V = u8> = oer_portable_bus_byte_registers::ByteField<Byte, V>;

/// The bus's fault at `site`, written to `record`.
pub(crate) fn bus_fault(
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
    address: Address,
) -> crate::fault::PhyFault {
    record.exhausted(site, crate::record::Transaction::AnalogBus(address));
    crate::fault::PhyFault
}

/// `phy_chip_i2c_readReg`: the bus's byte read, one transaction, its one
/// poll (the command's completion) an observation settle: its longest
/// stretch is 20 µs of polls and its accesses.
///
/// # Errors
///
/// A wait ran out: the record keeps the byte and `site`.
pub(crate) fn read_byte<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    byte: Byte,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<u8, crate::fault::PhyFault> {
    oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::read_byte(
        oer_soc_espressif_esp32s31_hal::radio::phy::registers::analog_master(registers),
        byte,
        crate::wait::poll::observed(counter, crate::wait::Polled::BusCommand),
    )
    .map_err(|fault| bus_fault(record, site, fault.address))
}

/// `phy_chip_i2c_writeReg`: the bus's byte write, one transaction, its two
/// polls (an idle host before the start, the completion) an observation
/// settle each: its longest stretch is 40 µs of polls and its accesses.
///
/// # Errors
///
/// A wait ran out: the record keeps the byte and `site`.
pub(crate) fn write_byte<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    byte: Byte,
    value: u8,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<(), crate::fault::PhyFault> {
    oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::write_byte(
        oer_soc_espressif_esp32s31_hal::radio::phy::registers::analog_master(registers),
        byte,
        value,
        crate::wait::poll::observed(counter, crate::wait::Polled::BusCommand),
    )
    .map_err(|fault| bus_fault(record, site, fault.address))
}

/// `phy_i2c_readReg_Mask`: the bus's field read, one transaction, its one
/// poll (the command's completion) an observation settle: its longest
/// stretch is 20 µs of polls and its accesses.
///
/// # Errors
///
/// A wait ran out: the record keeps the byte and `site`.
pub(crate) fn read_field<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
    V,
>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    field: RoutedField<V>,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<u8, crate::fault::PhyFault> {
    oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::read_field(
        oer_soc_espressif_esp32s31_hal::radio::phy::registers::analog_master(registers),
        field,
        crate::wait::poll::observed(counter, crate::wait::Polled::BusCommand),
    )
    .map_err(|fault| bus_fault(record, site, fault.address))
}

/// One RC-derived code of an analog filter, a byte of the vendor's parameters.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FilterCode(u8);

impl FilterCode {
    /// The code `code`.
    pub const fn new(code: u8) -> Self {
        Self(code)
    }

    /// The code.
    pub const fn get(self) -> u8 {
        self.0
    }
}

/// The five filter codes of the RC calibration, each named by the divisor it is made with. What
/// each filter is, is not established.
///
/// SOURCE(esp32s31): `phy_param` offsets 0xe9, 0xea, 0xed, 0xee and 0xf0, in the fields' order;
/// rev0 ROM `phy_filter_dcap_set` writes the first to block-0x67 registers 0x04, 0x05, 0x0c and
/// 0x0d and the second to 0x06, 0x07, 0x0e and 0x0f.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FilterCodes {
    pub primary_20: FilterCode,
    pub primary_40: FilterCode,
    pub auxiliary_36: FilterCode,
    pub auxiliary_40: FilterCode,
    /// The byte the analog I2C configuration writes into the four Bluetooth TX-power control
    /// registers (BBTOP `0x1c`, `0x1d` and both high registers, bit 6 set in the first).
    pub auxiliary_32: FilterCode,
}

impl FilterCodes {
    /// The five codes in the vendor's parameters' order.
    pub const fn codes(self) -> [u8; 5] {
        [
            self.primary_20.get(),
            self.primary_40.get(),
            self.auxiliary_36.get(),
            self.auxiliary_40.get(),
            self.auxiliary_32.get(),
        ]
    }

    /// The codes in [`Self::codes`]'s order, for a test.
    #[cfg(test)]
    pub(crate) const fn of([a, b, c, d, e]: [u8; 5]) -> Self {
        Self {
            primary_20: FilterCode(a),
            primary_40: FilterCode(b),
            auxiliary_36: FilterCode(c),
            auxiliary_40: FilterCode(d),
            auxiliary_32: FilterCode(e),
        }
    }

    pub(crate) const fn pac_inputs(
        self,
    ) -> oer_soc_espressif_esp32s31_hal::radio::phy::i2c::PhyFilterDcapInputs {
        oer_soc_espressif_esp32s31_hal::radio::phy::i2c::PhyFilterDcapInputs::new(
            self.primary_20.get(),
            self.primary_40.get(),
            self.auxiliary_36.get(),
            self.auxiliary_40.get(),
            self.auxiliary_32.get(),
        )
    }
}

/// The RFPLL's charge-pump byte as read: its value in bits 4 to 0 with the byte's other bits.
///
/// SOURCE(esp32s31): `phy_param` offset 0x18e, stored by libphy `phy_rf_init` and again, once
/// calibrated, by rev0 ROM `phy_rfpll_chgp_cal`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChargePumpByte(u8);

impl ChargePumpByte {
    /// Before a reading, the vendor's initial data.
    pub(crate) const ZERO: Self = Self(0);

    /// The byte as read.
    pub(crate) const fn read(byte: u8) -> Self {
        Self(byte)
    }

    /// The byte.
    pub const fn get(self) -> u8 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRfInitParameterSnapshot {
    rc: RcCalibration,
    charge_pump: ChargePumpByte,
}

impl PhyRfInitParameterSnapshot {
    pub const fn new(rc: RcCalibration, charge_pump: ChargePumpByte) -> Self {
        Self { rc, charge_pump }
    }

    /// The RC calibration the parameters were made from.
    pub const fn rc(self) -> RcCalibration {
        self.rc
    }

    pub const fn filter_dcap(self) -> FilterCodes {
        self.rc.filter_dcap()
    }

    pub const fn charge_pump(self) -> ChargePumpByte {
        self.charge_pump
    }

    pub const fn with_charge_pump(self, charge_pump: ChargePumpByte) -> Self {
        Self {
            rc: self.rc,
            charge_pump,
        }
    }

    pub(crate) const fn pac_initialization_stage_one_inputs(
        self,
    ) -> oer_soc_espressif_esp32s31_hal::radio::phy::i2c::PhyI2cInitializationStageOneInputs {
        oer_soc_espressif_esp32s31_hal::radio::phy::i2c::PhyI2cInitializationStageOneInputs::new(
            self.charge_pump.get(),
            self.rc.filter_dcap().auxiliary_40.get(),
        )
    }

    const fn pac_command_memory_inputs(self) -> hal_phy_i2c::PhyI2cCommandMemoryInputs {
        hal_phy_i2c::PhyI2cCommandMemoryInputs::new(
            self.charge_pump.get(),
            self.rc.filter_dcap().primary_20.get(),
            self.rc.filter_dcap().primary_40.get(),
            self.rc.filter_dcap().auxiliary_36.get(),
            self.rc.filter_dcap().auxiliary_40.get(),
            self.rc.filter_dcap().auxiliary_32.get(),
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RfpllChargePumpOutcome {
    pub byte: ChargePumpByte,
    pub lock: crate::wait::Seen,
}

#[cfg(test)]
mod tests;
