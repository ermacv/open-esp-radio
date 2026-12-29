//! The timer groups' clock words over the journal: each atom's stores, in
//! their order, and the fields they leave.

use oer_soc_espressif_esp32s31_pac::instances;
use std::vec::Vec;

use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{JournalLog, Probe};
use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::{HpSysClkrstTimg0, HpSysClkrstTimg1};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

use super::*;

#[test]
fn group_zero_s_timer_runs_on_the_crystal_in_one_store_its_reset_kept() {
    for fill in [0, u32::MAX] {
        let log = JournalLog::new(FromFacts);
        log.fill(fill);
        TimerGroup0Clock::new(HpSysClkrstTimg0::new(Block::hooked_at(
            &log,
            instances::HpSysClkrst,
        )))
        .start_timer0_clock();
        let stores = log.told(&[|at| {
            HpSysClkrstTimg0::<Hooked<'_, Probe, instances::HpSysClkrst>>::new(Block::hooked(at))
                .read_timergrp0_ctrl0()
        }]);
        assert_eq!(stores.len(), 1);
        let word = HpSysClkrstTimg0::new(Block::hooked_at(&log, instances::HpSysClkrst))
            .read_timergrp0_ctrl0();
        assert_eq!(
            word.reg_timergrp0_t0_src_sel(),
            RegTimergrp0T0SrcSel::Xtal.bits()
        );
        assert_eq!(word.reg_timergrp0_t0_clk_en(), ClockGate::Enabled);
        // The group's reset as found: asserted where the word was all ones.
        let reset = if fill == 0 {
            Reset::Released
        } else {
            Reset::Asserted
        };
        assert_eq!(word.reg_timergrp0_rst_en(), reset);
    }
}

#[test]
fn group_one_runs_from_a_reset_pulse_with_its_watchdog_and_its_first_timer_on_the_crystal() {
    let log = JournalLog::new(FromFacts);
    let _running = TimerGroup1Clock::new(HpSysClkrstTimg1::new(Block::hooked_at(
        &log,
        instances::HpSysClkrst,
    )))
    .run_from_reset();
    let resets = log.told(&[|at| {
        HpSysClkrstTimg1::<Hooked<'_, Probe, instances::HpSysClkrst>>::new(Block::hooked(at))
            .read_timergrp1_ctrl0()
            .reg_timergrp1_rst_en()
    }]);
    let resets: Vec<_> = resets.into_iter().map(|(_, reset)| reset).collect();
    // The bus clock, the reset asserted, released, then the clocks.
    assert_eq!(
        resets,
        [
            Reset::Released,
            Reset::Asserted,
            Reset::Released,
            Reset::Released
        ]
    );
    let word = HpSysClkrstTimg1::new(Block::hooked_at(&log, instances::HpSysClkrst))
        .read_timergrp1_ctrl0();
    assert_eq!(word.reg_timergrp1_apb_clk_en(), ClockGate::Enabled);
    assert_eq!(word.reg_timergrp1_wdt_clk_en(), ClockGate::Enabled);
    assert_eq!(word.reg_timergrp1_t0_clk_en(), ClockGate::Enabled);
    assert_eq!(word.reg_timergrp1_t1_clk_en(), ClockGate::Disabled);
    assert_eq!(
        word.reg_timergrp1_wdt_src_sel(),
        RegTimergrp1WdtSrcSel::Xtal.bits()
    );
    assert_eq!(
        word.reg_timergrp1_t0_src_sel(),
        RegTimergrp1T0SrcSel::Xtal.bits()
    );
}
