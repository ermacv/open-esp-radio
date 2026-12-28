//! The timer groups' clock words over the journal: each atom's stores, in
//! their order, and the fields they leave.

use std::vec::Vec;

use oer_portable_machine_mmio::Block;
use oer_portable_machine_model::{AsWritten, Direction, JournalLog};
use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::{HpSysClkrstTimg0, HpSysClkrstTimg1};
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::*;

type Log = JournalLog<AsWritten>;

fn stores(log: &Log) -> Vec<u32> {
    log.accesses()
        .into_iter()
        .filter(|access| access.direction == Direction::Write)
        .map(|access| access.value)
        .collect()
}

#[test]
fn group_zero_s_timer_runs_on_the_crystal_in_one_store_its_reset_kept() {
    for fill in [0, u32::MAX] {
        let mut log = JournalLog::new(AsWritten);
        let memory = log.block(regions::hp_sys_clkrst::REGION, fill);
        TimerGroup0Clock::new(HpSysClkrstTimg0::new(
            Block::hooked(&log, memory).expect("the word"),
        ))
        .start_timer0_clock();
        assert_eq!(stores(&log).len(), 1);
        let word = HpSysClkrstTimg0::new(Block::hooked(&log, memory).expect("the word"))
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
    let mut log = JournalLog::new(AsWritten);
    let memory = log.block(regions::hp_sys_clkrst::REGION, 0);
    let _running = TimerGroup1Clock::new(HpSysClkrstTimg1::new(
        Block::hooked(&log, memory).expect("the word"),
    ))
    .run_from_reset();
    let resets: Vec<u32> = stores(&log)
        .into_iter()
        .map(|word| {
            use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::timergrp1_ctrl0::{
                REG_TIMERGRP1_RST_EN_START, REG_TIMERGRP1_RST_EN_WIDTH,
            };
            oer_portable_values_bounded::bits::U32::<REG_TIMERGRP1_RST_EN_WIDTH>::field::<
                REG_TIMERGRP1_RST_EN_START,
            >(word)
            .get()
        })
        .collect();
    // The bus clock, the reset asserted, released, then the clocks.
    assert_eq!(
        resets,
        [
            Reset::Released.bits().get(),
            Reset::Asserted.bits().get(),
            Reset::Released.bits().get(),
            Reset::Released.bits().get(),
        ]
    );
    let word = HpSysClkrstTimg1::new(Block::hooked(&log, memory).expect("the word"))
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
