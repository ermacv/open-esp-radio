//! The device on a journal of register accesses, against the PAC's accessors.

use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{JournalLog, Unmarked, compare_runs};
use oer_soc_espressif_esp32s31_pac::instances;
use oer_soc_espressif_esp32s31_pac::pmu::PmuActiveCkPower;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

use super::*;

type Log = JournalLog<FromFacts, Unmarked>;
type Parts<'l> = (
    PmuRadio<Hooked<'l, Log, instances::Pmu>>,
    PmuActiveCkPower<Hooked<'l, Log, instances::Pmu>>,
);

/// `run` over the PMU's two parts, every word `kept` by the reset.
fn over(log: &mut Log, kept: u32, run: impl FnOnce(Parts<'_>)) {
    log.fill(kept);
    let log = &*log;
    run((
        PmuRadio::new(Block::hooked_at(log, instances::Pmu)),
        PmuActiveCkPower::new(Block::hooked_at(log, instances::Pmu)),
    ));
}

/// `operation` makes the accesses of `expected`, over words of zeros and of ones.
fn same(
    operation: impl for<'l> Fn(&mut RadioSupply<Hooked<'l, Log, instances::Pmu>>),
    expected: impl for<'l> Fn(&mut PmuRadio<Hooked<'l, Log, instances::Pmu>>),
) {
    for kept in [0, u32::MAX] {
        let parted = compare_runs(
            || FromFacts,
            |log| over(log, kept, |(pmu, _)| operation(&mut RadioSupply::new(pmu))),
            |log| over(log, kept, |(mut pmu, _)| expected(&mut pmu)),
        );
        assert_eq!(parted, None, "over {kept:#x}");
    }
}

/// The RF circuits' power by its field, the ties by a store that reads nothing.
///
/// SOURCE: BLOB_LIBPHY_PHY_XPD_RF_NEW_20260907 names the bits 31:16 of `RF_PWC`, and bit 28 of
/// `IMM_HP_CK_POWER_0`.
#[test]
fn the_rf_circuits_power_is_a_field_and_the_analog_bus_s_tie_a_trigger() {
    same(
        |radio| {
            radio.power_rf_circuits();
            radio.tie_baseband_i2c();
            radio.cut_rf_circuits();
            radio.clear_immediate_ties();
        },
        |pmu| {
            pmu.modify_rf_pwc(|w| {
                w.set_xpd_rf_circuit(XpdRfCircuit::PoweredOn);
            });
            pmu.trigger_imm_hp_ck_power_0_tie_high_xpd_bb_i2c();
            pmu.modify_rf_pwc(|w| {
                w.set_xpd_rf_circuit(XpdRfCircuit::PoweredOff);
            });
            pmu.trigger_imm_hp_ck_power_0(|_| {});
        },
    );
}

/// `port/esp32s31/pmu_init.c`: the modem's code, then the update of the modem's gates and that of
/// the switch, each a trigger's store; and no other word.
///
/// SOURCE: ESP_IDF_4D59230D_S31_PMU_ACTIVE_ICG.
#[test]
fn a_code_counts_by_two_updates_and_keeps_the_word_s_other_bits() {
    type Operation = for<'l> fn(&mut RadioSupply<Hooked<'l, Log, instances::Pmu>>);
    let codes: [(Operation, HpActiveDigIcgModemCode, u32); 2] = [
        (
            |radio| radio.gate_as_active(),
            HpActiveDigIcgModemCode::Active,
            2,
        ),
        (
            |radio| radio.gate_as_asleep(),
            HpActiveDigIcgModemCode::Sleep,
            0,
        ),
    ];
    for (operation, code, number) in codes {
        assert_eq!(code.bits().get(), number);
        same(operation, |pmu| {
            pmu.modify_hp_active_icg_modem(|w| {
                w.set_hp_active_dig_icg_modem_code(code.into());
            });
            pmu.trigger_imm_modem_icg_update_dig_icg_modem_en();
            pmu.trigger_imm_sleep_sysclk_update_dig_icg_switch();
        });
    }
}

/// Whatever a reset kept: the RF circuits, the baseband's analog bus and the
/// modem's code, each at its power-on value, then the two updates that make the
/// code count. No other word of the PMU is written, no other field changed.
#[test]
fn the_radio_s_power_is_put_at_rest_and_nothing_else_is_written() {
    for kept in [0, u32::MAX] {
        let parted = compare_runs(
            || FromFacts,
            |log| {
                over(log, kept, |(pmu, active)| {
                    RadioSupply::new(pmu).rest(&mut ActivePower::new(active));
                });
            },
            |log| {
                over(log, kept, |(mut pmu, mut active)| {
                    pmu.modify_rf_pwc(|w| {
                        w.set_xpd_rf_circuit(XpdRfCircuit::PoweredOff);
                    });
                    active.modify_hp_active_hp_ck_power(|w| {
                        w.clear_hp_active_xpd_bb_i2c();
                    });
                    pmu.modify_hp_active_icg_modem(|w| {
                        w.set_hp_active_dig_icg_modem_code(HpActiveDigIcgModemCode::Sleep.into());
                    });
                    pmu.trigger_imm_modem_icg_update_dig_icg_modem_en();
                    pmu.trigger_imm_sleep_sysclk_update_dig_icg_switch();
                });
            },
        );
        assert_eq!(parted, None, "over {kept:#x}");
    }
}
