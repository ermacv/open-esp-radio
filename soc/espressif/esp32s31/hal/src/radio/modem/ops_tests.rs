//! The modem's register operations on the journal: each against the stores that its source makes,
//! written out through the PAC's accessors on a second journal, over zeros and over ones.
//!
//! The expectations are read from ESP-IDF's functions, which a test names, and not from ours. A
//! number stands where the source has one: the PAC's names cannot be wrong in both places there
//! ([`the_words_that_the_source_gives_as_numbers`]).
//!
//! SOURCE: ESP-IDF b30ad8ba, `esp_hw_support/modem/`, but where a test names another.

use oer_portable_machine_model::{AsWritten, Direction, JournalLog};
use oer_soc_espressif_esp32s31_pac::{
    hp_sys_clkrst::modem_ctrl0::RegModemClkEn,
    pmu::{hp_active_icg_modem::HpActiveDigIcgModemCode, rf_pwc::XpdRfCircuit},
};
use std::vec::Vec;

use super::ops;
use crate::{
    phy_pac_mut,
    radio::phy::{
        RadioPhyRegisters,
        on_journal::{Placement, on_journal, same_accesses},
    },
};

type Registers<'a> = RadioPhyRegisters<Placement<'a, AsWritten>>;

/// `operation` makes the accesses of `expected`, over zeros and over ones.
fn same(operation: impl Fn(&mut Registers<'_>), expected: impl Fn(&mut Registers<'_>)) {
    for fill in [0, u32::MAX] {
        same_accesses(
            || AsWritten,
            fill,
            |hardware| operation(phy_pac_mut(hardware)),
            |hardware| expected(phy_pac_mut(hardware)),
        );
    }
}

/// The words that `operation` stores over zeros, in their order.
fn stores(operation: impl FnOnce(&mut Registers<'_>)) -> Vec<u32> {
    let mut log = JournalLog::new(AsWritten);
    on_journal(&mut log, 0, |hardware| operation(phy_pac_mut(hardware)));
    log.accesses()
        .into_iter()
        .filter(|access| access.direction == Direction::Write)
        .map(|access| access.value)
        .collect()
}

/// `port/esp32s31/pmu_init.c`: the modem's code of the active state, then the update of the modem's
/// gates and that of the switch, each a trigger's store.
///
/// SOURCE: ESP_IDF_4D59230D_S31_PMU_ACTIVE_ICG.
#[test]
fn the_active_state_s_code_counts_by_two_updates() {
    same(
        |r| {
            r.select_hp_active_modem_icg();
            r.apply_modem_icg_selection();
            r.apply_sleep_icg_selection();
        },
        |r| {
            let pmu = &mut r.peripherals.pmu_radio;
            pmu.modify_hp_active_icg_modem(|w| {
                w.set_hp_active_dig_icg_modem_code(HpActiveDigIcgModemCode::Active.into());
            });
            pmu.trigger_imm_modem_icg_update_dig_icg_modem_en();
            pmu.trigger_imm_sleep_sysclk_update_dig_icg_switch();
        },
    );
}

/// The bus clock of the modem's registers, by its one field.
#[test]
fn the_bus_clock_is_a_field() {
    same(
        |r| r.enable_modem_register_bus_clock(),
        |r| {
            r.peripherals.hp_sys_clkrst_radio.modify_modem_ctrl0(|w| {
                w.set_reg_modem_clk_en(RegModemClkEn::Enabled);
            });
        },
    );
    same(
        |r| ops::disable_modem_register_bus_clock(&mut r.peripherals.hp_sys_clkrst_radio),
        |r| {
            r.peripherals.hp_sys_clkrst_radio.modify_modem_ctrl0(|w| {
                w.set_reg_modem_clk_en(RegModemClkEn::Disabled);
            });
        },
    );
}

/// The RF circuits' power by its field, and the tie of the analog bus's by its trigger.
///
/// SOURCE: S31_PMU_HEADERS, BLOB_LIBPHY_PHY_OPEN_I2C_XPD_NEW.
#[test]
fn the_rf_circuits_power_is_a_field_and_the_analog_bus_s_tie_a_trigger() {
    same(
        |r| r.power_on_rf_circuits(),
        |r| {
            r.peripherals.pmu_radio.modify_rf_pwc(|w| {
                w.set_xpd_rf_circuit(XpdRfCircuit::PoweredOn);
            });
        },
    );
    same(
        |r| r.power_off_rf_circuits(),
        |r| {
            r.peripherals.pmu_radio.modify_rf_pwc(|w| {
                w.set_xpd_rf_circuit(XpdRfCircuit::PoweredOff);
            });
        },
    );
    same(
        |r| r.tie_baseband_i2c_power(),
        |r| {
            r.peripherals
                .pmu_radio
                .trigger_imm_hp_ck_power_0_tie_high_xpd_bb_i2c();
        },
    );
}

/// The words that a source gives as numbers, each over a memory of zeros.
#[test]
fn the_words_that_the_source_gives_as_numbers() {
    // SOURCE: BLOB_LIBPHY_PHY_XPD_RF_NEW_20260907 names the bits 31:16 of `RF_PWC`, and bit 28 of
    // `IMM_HP_CK_POWER_0`.
    assert_eq!(stores(|r| r.power_on_rf_circuits()), [0xffff_0000]);
    assert_eq!(stores(|r| r.tie_baseband_i2c_power()), [1 << 28]);
}
