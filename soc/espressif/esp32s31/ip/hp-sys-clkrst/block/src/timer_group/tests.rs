//! The timer groups' clock words over the journal: each atom's stores, in
//! their order, and the fields they leave.

use oer_soc_espressif_esp32s31_pac::instances;
use std::vec::Vec;

use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{JournalLog, Probe};
use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::{HpSysClkrstTimg0, HpSysClkrstTimg1};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

use super::*;

const ON: ClockGate = ClockGate::Enabled;
const OFF: ClockGate = ClockGate::Disabled;

/// A group's word: its bus clock, its watchdog's, its timers' and its reset.
type Word = (ClockGate, ClockGate, [ClockGate; 2], Reset);
type Placed<'l> = Hooked<'l, JournalLog<FromFacts>, instances::HpSysClkrst>;

/// The stores of `run` over group zero's word, which `fill` stood in before.
fn zero(fill: u32, run: impl for<'l> FnOnce(TimerGroup0Clock<Placed<'l>>)) -> Vec<Word> {
    let log = JournalLog::new(FromFacts);
    log.fill(fill);
    run(TimerGroup0Clock::new(HpSysClkrstTimg0::new(
        Block::hooked_at(&log, instances::HpSysClkrst),
    )));
    log.told(&[|at| {
        let word =
            HpSysClkrstTimg0::<Hooked<'_, Probe, instances::HpSysClkrst>>::new(Block::hooked(at))
                .read_timergrp0_ctrl0();
        (
            word.reg_timergrp0_apb_clk_en(),
            word.reg_timergrp0_wdt_clk_en(),
            [
                word.reg_timergrp0_t0_clk_en(),
                word.reg_timergrp0_t1_clk_en(),
            ],
            word.reg_timergrp0_rst_en(),
        )
    }])
    .into_iter()
    .map(|(_, word)| word)
    .collect()
}

fn one(fill: u32, run: impl for<'l> FnOnce(TimerGroup1Found<Placed<'l>>)) -> Vec<Word> {
    let log = JournalLog::new(FromFacts);
    log.fill(fill);
    run(TimerGroup1Found::new(HpSysClkrstTimg1::new(
        Block::hooked_at(&log, instances::HpSysClkrst),
    )));
    log.told(&[|at| {
        let word =
            HpSysClkrstTimg1::<Hooked<'_, Probe, instances::HpSysClkrst>>::new(Block::hooked(at))
                .read_timergrp1_ctrl0();
        (
            word.reg_timergrp1_apb_clk_en(),
            word.reg_timergrp1_wdt_clk_en(),
            [
                word.reg_timergrp1_t0_clk_en(),
                word.reg_timergrp1_t1_clk_en(),
            ],
            word.reg_timergrp1_rst_en(),
        )
    }])
    .into_iter()
    .map(|(_, word)| word)
    .collect()
}

/// What stood in the word: its gates and its reset.
const FOUND: [(u32, ClockGate, Reset); 2] =
    [(0, OFF, Reset::Released), (u32::MAX, ON, Reset::Asserted)];

/// Found shut or open, the group is open in one store and shut in one, by either guard. Its reset stays
/// as found: a pulse would give the watchdog its flash boot protection back.
#[test]
fn group_zero_is_open_as_long_as_its_guard_and_its_reset_is_kept() {
    for (fill, timers, reset) in FOUND {
        let expected = [(ON, ON, [timers; 2], reset), (OFF, OFF, [OFF; 2], reset)];
        assert_eq!(zero(fill, |mut group| drop(group.open())), expected);
        assert_eq!(zero(fill, |group| drop(group.into_open())), expected);
    }
}

#[test]
fn a_group_s_timer_runs_alone_in_one_store() {
    for (fill, _, reset) in FOUND {
        assert_eq!(
            zero(fill, |group| drop(group.run_timer())),
            [(ON, OFF, [ON, OFF], reset)]
        );
    }
    // Shut again it is as its guard leaves it, and it opens as the first time.
    let (run, shut) = ((ON, OFF, [ON, OFF]), (OFF, OFF, [OFF; 2]));
    for (fill, _, reset) in FOUND {
        assert_eq!(
            zero(fill, |group| drop(group.run_timer().shut().run_timer())),
            [run, shut, run].map(|(bus, watchdog, timers)| (bus, watchdog, timers, reset))
        );
    }
    let made = one(0, |group| {
        drop(group.from_reset(|_| {}).run_timer().shut());
    });
    assert_eq!(made.last(), Some(&(OFF, OFF, [OFF; 2], Reset::Released)));
    let made = one(0, |group| {
        drop(group.from_reset(|_| {}).run_timer());
    });
    assert_eq!(made.last(), Some(&(ON, OFF, [ON, OFF], Reset::Released)));
}

/// The bus clock, the reset's pulse, the watchdog's clock, the stop, and every clock shut.
#[test]
fn group_one_is_reset_once_open_for_its_watchdog_s_stop_and_shut_behind_it() {
    for (fill, found, held) in FOUND {
        let made = one(fill, |group| drop(group.from_reset(|_| {})));
        assert_eq!(
            made,
            [
                (ON, found, [found; 2], held),
                (ON, found, [found; 2], Reset::Asserted),
                (ON, found, [found; 2], Reset::Released),
                (ON, ON, [OFF; 2], Reset::Released),
                (OFF, OFF, [OFF; 2], Reset::Released),
            ]
        );
    }
}
