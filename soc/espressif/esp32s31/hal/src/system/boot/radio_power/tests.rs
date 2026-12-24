use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{AsWritten, JournalLog, Unmarked, compare_runs};
use oer_soc_espressif_esp32s31_ip_pmu_block::ActivePower;
use oer_soc_espressif_esp32s31_pac::pmu::{
    PmuActiveCkPower, PmuRadio, hp_active_icg_modem::HpActiveDigIcgModemCode, rf_pwc::XpdRfCircuit,
};
use oer_soc_espressif_esp32s31_testing_models::regions::pmu::REGION;

use super::RadioPower;

type Log = JournalLog<AsWritten, Unmarked>;
type Parts<'l> = (PmuRadio<Hooked<'l, Log>>, PmuActiveCkPower<Hooked<'l, Log>>);

/// `run` over the PMU's two parts, every word `kept` by the reset.
fn over(log: &mut Log, kept: u32, run: fn(Parts<'_>)) {
    let memory = log.block(REGION, kept);
    let log = &*log;
    run((
        PmuRadio::new(Block::hooked(log, memory).expect("the memory holds the block")),
        PmuActiveCkPower::new(Block::hooked(log, memory).expect("the memory holds the block")),
    ));
}

/// Whatever a reset kept: the RF circuits, the baseband's analog bus and the
/// modem's code, each at its power-on value, then the two updates that make the
/// code count. No other word of the PMU is written, no other field changed.
#[test]
fn the_radio_s_power_is_put_at_rest_and_nothing_else_is_written() {
    for kept in [0, u32::MAX] {
        let parted = compare_runs(
            || AsWritten,
            |log| {
                over(log, kept, |(pmu, active)| {
                    RadioPower::new(pmu).rest(&mut ActivePower::new(active));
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
