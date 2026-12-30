//! The vendor's own operations for an answer to a Trigger, exactly.
#![allow(clippy::all, clippy::pedantic, clippy::restriction)]
use super::{Devices, Made, Pair, Start, Step, Structures};
use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_wifi_mac_block::registers::{
    dictionaries::TriggerBasedTid,
    ersu_and_vht_control::TbCareCcaAndNav,
    he_default_control::{UlMuDataDisable, UlMuDisable},
    he_obss_narrow_band_ru_control::GlobalDisable,
};
use oer_ip_espressif_wifi_mac_block::{PartialRu, TxPowerIndex, with_open};
use oer_portable_machine_model::JournalLog;
use oer_portable_values_bounded::Index;

const POWERS: [u32; 3] = [0, 0x2b, 0x3f];
const fn cases<const N: usize>() -> [u32; N] {
    let mut all = [0; N];
    let mut at = 0;
    while at < N {
        all[at] = at as u32;
        at += 1;
    }
    all
}
fn same(vendor: &[Step]) -> Vec<Step> {
    vendor.to_vec()
}

pub const UL_MU: Pair<u32> = Pair {
    name: "ul-mu",
    vendor: "hal_he_set_ul_mu",
    ours: "the same",
    start: Start::Mac,
    first: None,
    arguments: |case| vec![(Reg::A0, case & 1), (Reg::A1, case >> 1)],
    structures: Some(Structures {
        given: |_| super::mac_start::operating_system(),
        left: |_| Vec::new(),
    }),
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &cases::<4>(),
    starts: super::Starts::ZerosAndOnes,
    models: super::as_written,
    run_ours: ul_mu,
    answered: &[],
    differences: &[],
    expected: super::Expected::Call(same),
};
fn ul_mu<'c>(
    case: u32,
    _: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    with_open(
        log,
        oer_soc_espressif_esp32s31_testing_models::regions::wifi_mac::Instance,
        |mac| {
            let run = mac.set_he_uplink_multi_user_disable(
                if case & 1 == 1 {
                    UlMuDisable::Disabled
                } else {
                    UlMuDisable::Enabled
                },
                if case >> 1 == 1 {
                    UlMuDataDisable::Disabled
                } else {
                    UlMuDataDisable::Enabled
                },
            );
            run
        },
    );
    Ok(Made::accesses(log))
}

pub const TB_CARE: Pair<u32> = Pair {
    name: "tb-care",
    vendor: "dbg_tb_ignore_cca_enable",
    ours: "the same",
    start: Start::Mac,
    first: None,
    arguments: |case| vec![(Reg::A0, case)],
    structures: Some(Structures {
        given: |_| super::mac_start::operating_system(),
        left: |_| Vec::new(),
    }),
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &cases::<2>(),
    starts: super::Starts::ZerosAndOnes,
    models: super::as_written,
    run_ours: tb_care,
    answered: &[],
    differences: &[],
    expected: super::Expected::Call(same),
};
fn tb_care<'c>(
    case: u32,
    _: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    with_open(
        log,
        oer_soc_espressif_esp32s31_testing_models::regions::wifi_mac::Instance,
        |mac| {
            let run = mac.set_he_trigger_based_cca_and_nav_care(if case == 0 {
                TbCareCcaAndNav::Enabled
            } else {
                TbCareCcaAndNav::Disabled
            });
            run
        },
    );
    Ok(Made::accesses(log))
}

pub const NARROW_RU: Pair<u32> = Pair {
    name: "narrow-ru",
    vendor: "hal_he_disable_obss_narrow_bw_ru",
    ours: "the same",
    start: Start::Mac,
    first: None,
    arguments: |case| vec![(Reg::A0, case)],
    structures: Some(Structures {
        given: |_| super::mac_start::operating_system(),
        left: |_| Vec::new(),
    }),
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &cases::<2>(),
    starts: super::Starts::ZerosAndOnes,
    models: super::as_written,
    run_ours: narrow_ru,
    answered: &[],
    differences: &[],
    expected: super::Expected::Call(same),
};
fn narrow_ru<'c>(
    case: u32,
    _: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    with_open(
        log,
        oer_soc_espressif_esp32s31_testing_models::regions::wifi_mac::Instance,
        |mac| {
            let run = mac.set_he_obss_narrow_band_ru(if case == 0 {
                GlobalDisable::Enabled
            } else {
                GlobalDisable::Disabled
            });
            run
        },
    );
    Ok(Made::accesses(log))
}

pub const RU_POWER: Pair<u32> = Pair {
    name: "ru-power",
    vendor: "hal_mac_set_tb_max_pwr",
    ours: "the same",
    start: Start::Mac,
    first: None,
    arguments: |case| {
        vec![
            (Reg::A0, case % 62),
            (Reg::A1, POWERS[(case / 62) as usize]),
        ]
    },
    structures: Some(Structures {
        given: |_| super::mac_start::operating_system(),
        left: |_| Vec::new(),
    }),
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &cases::<186>(),
    starts: super::Starts::ZerosAndOnes,
    models: super::as_written,
    run_ours: ru_power,
    answered: &[],
    differences: &[],
    expected: super::Expected::Call(same),
};
fn ru_power<'c>(
    case: u32,
    _: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    with_open(
        log,
        oer_soc_espressif_esp32s31_testing_models::regions::wifi_mac::Instance,
        |mac| {
            let run = if let Some(ru) = PartialRu::from_trigger_encoding((case % 62) as u8) {
                mac.set_partial_ru_power(
                    ru,
                    TxPowerIndex::of_code(POWERS[(case / 62) as usize] as u8),
                );
            };
            run
        },
    );
    Ok(Made::accesses(log))
}

pub const TID_SET: Pair<u32> = Pair {
    name: "tid-set",
    vendor: "hal_he_set_tid_bitmap",
    ours: "the same",
    start: Start::Mac,
    first: None,
    arguments: |case| vec![(Reg::A0, case)],
    structures: Some(Structures {
        given: |_| super::mac_start::operating_system(),
        left: |_| Vec::new(),
    }),
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &cases::<8>(),
    starts: super::Starts::ZerosAndOnes,
    models: super::as_written,
    run_ours: tid_set,
    answered: &[],
    differences: &[],
    expected: super::Expected::Call(same),
};
fn tid_set<'c>(
    case: u32,
    _: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    with_open(
        log,
        oer_soc_espressif_esp32s31_testing_models::regions::wifi_mac::Instance,
        |mac| {
            let run = mac
                .set_he_trigger_based_tid(Index::residue(case as usize), TriggerBasedTid::Enabled);
            run
        },
    );
    Ok(Made::accesses(log))
}

pub const TID_CLEAR: Pair<u32> = Pair {
    name: "tid-clear",
    vendor: "hal_he_clr_tid_bitmap",
    ours: "the same",
    start: Start::Mac,
    first: None,
    arguments: |case| vec![(Reg::A0, case)],
    structures: Some(Structures {
        given: |_| super::mac_start::operating_system(),
        left: |_| Vec::new(),
    }),
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &cases::<8>(),
    starts: super::Starts::ZerosAndOnes,
    models: super::as_written,
    run_ours: tid_clear,
    answered: &[],
    differences: &[],
    expected: super::Expected::Call(same),
};
fn tid_clear<'c>(
    case: u32,
    _: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    with_open(
        log,
        oer_soc_espressif_esp32s31_testing_models::regions::wifi_mac::Instance,
        |mac| {
            let run = mac
                .set_he_trigger_based_tid(Index::residue(case as usize), TriggerBasedTid::Disabled);
            run
        },
    );
    Ok(Made::accesses(log))
}
