//! The code on a journal of register accesses, against the PAC's accessors.

use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{JournalLog, Unmarked, compare_runs};
use oer_soc_espressif_esp32s31_pac::instances;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

use super::*;

type Log = JournalLog<FromFacts, Unmarked>;
type Part<'l> = PmuModemGating<Hooked<'l, Log, instances::Pmu>>;

fn part(log: &mut Log, kept: u32) -> Part<'_> {
    log.fill(kept);
    PmuModemGating::new(Block::hooked_at(&*log, instances::Pmu))
}

/// `operation` makes the accesses of `expected`, over words of zeros and of ones.
fn same(
    operation: impl for<'l> Fn(&mut ModemGating<Hooked<'l, Log, instances::Pmu>>),
    expected: impl for<'l> Fn(&mut Part<'l>),
) {
    for kept in [0, u32::MAX] {
        let parted = compare_runs(
            || FromFacts,
            |log| operation(&mut ModemGating::new(part(log, kept))),
            |log| expected(&mut part(log, kept)),
        );
        assert_eq!(parted, None, "over {kept:#x}");
    }
}

/// `port/esp32s31/pmu_init.c`: the modem's code, then the update of the modem's gates and that of
/// the switch, each a trigger's store; and no other word.
///
/// SOURCE: ESP_IDF_4D59230D_S31_PMU_ACTIVE_ICG.
#[test]
fn a_code_counts_by_two_updates_and_keeps_the_word_s_other_bits() {
    type Operation = for<'l> fn(&mut ModemGating<Hooked<'l, Log, instances::Pmu>>);
    let codes: [(Operation, HpActiveDigIcgModemCode, u32); 2] = [
        (
            |gating| gating.gate_as_active(),
            HpActiveDigIcgModemCode::Active,
            2,
        ),
        (
            |gating| gating.gate_as_asleep(),
            HpActiveDigIcgModemCode::Sleep,
            0,
        ),
    ];
    for (operation, code, number) in codes {
        assert_eq!(code.bits().get(), number);
        same(operation, |part| {
            part.modify_hp_active_icg_modem(|w| {
                w.set_hp_active_dig_icg_modem_code(code.into());
            });
            part.trigger_imm_modem_icg_update_dig_icg_modem_en();
            part.trigger_imm_sleep_sysclk_update_dig_icg_switch();
        });
    }
}
