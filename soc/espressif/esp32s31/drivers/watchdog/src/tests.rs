//! The bootstrap's and the runtime's watchdog steps over the register
//! journal, the words answered as written: each test reads the order of
//! the stores, block by block and word by word, from the journal.

use std::vec::Vec;

use oer_ip_espressif_timg_block::registers::{Watchdog, wdtconfig0, wdtwprotect};
use oer_portable_machine_mmio::Block;
use oer_portable_machine_model::{AsWritten, Direction, JournalBlock, JournalLog, offset};
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::{
    hp_sys_clkrst::{HpSysClkrstTimg0, HpSysClkrstTimg1},
    rtc_wdt::{LpWdt, LpWdtSwd, config0, config1, feed, swd_config, swd_wprotect, wprotect},
};
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::*;

type Log = JournalLog<AsWritten>;

/// The key both kinds of watchdog take, as the vendor names it.
///
/// SOURCE: ESP-IDF 4d80c1b2 `mwdt_ll.h:243` and `rwdt_ll.h:25-27`.
const UNLOCK: u32 = 0x50D8_3AA1;

/// The journal's four memories: both timer groups, the clock keeper and
/// the LP watchdog block, each word filled with `fill`.
struct Memories {
    timg0: JournalBlock,
    timg1: JournalBlock,
    clkrst: JournalBlock,
    lp_wdt: JournalBlock,
}

fn journal(fill: u32) -> (Log, Memories) {
    let mut log = JournalLog::new(AsWritten);
    let memories = Memories {
        timg0: log.block(regions::timg0::REGION, fill),
        timg1: log.block(regions::timg1::REGION, fill),
        clkrst: log.block(regions::hp_sys_clkrst::REGION, fill),
        lp_wdt: log.block(regions::lp_wdt::REGION, fill),
    };
    (log, memories)
}

/// A store, by its block's watchdog or word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    /// A main watchdog's key word, by its group.
    MainKey(u8, u32),
    /// A main watchdog's configuration word, by its group: the enable and
    /// the flash boot protection as stored, and whether it latches.
    MainConfig(u8, bool, bool, bool),
    /// A timer group's clock word, by its group.
    GroupClock(u8),
    RtcKey(u32),
    RtcHold(u32),
    /// The RTC watchdog's configuration word: stage 0's action, the enable
    /// and the flash boot protection as stored.
    RtcConfig(u32, bool, bool),
    RtcFeed,
    SuperKey(u32),
    SuperConfig,
}

fn bit<const W: u32, const S: u32>(word: u32) -> bool {
    U32::<W>::field::<S>(word).get() != 0
}

fn steps(log: &Log) -> Vec<Step> {
    log.accesses()
        .into_iter()
        .filter(|access| access.direction == Direction::Write)
        .map(|access| {
            let word = access.value;
            let main = |group| {
                use wdtconfig0::*;
                if access.offset == offset!(wdtwprotect::OFFSET) {
                    Step::MainKey(group, word)
                } else if access.offset == offset!(wdtconfig0::OFFSET) {
                    Step::MainConfig(
                        group,
                        bit::<WDT_EN_WIDTH, WDT_EN_START>(word),
                        bit::<WDT_FLASHBOOT_MOD_EN_WIDTH, WDT_FLASHBOOT_MOD_EN_START>(word),
                        bit::<WDT_CONF_UPDATE_EN_WIDTH, WDT_CONF_UPDATE_EN_START>(word),
                    )
                } else {
                    panic!("a store of no word of the stop: {:?}", access.offset)
                }
            };
            if access.region == regions::timg0::REGION {
                main(0)
            } else if access.region == regions::timg1::REGION {
                main(1)
            } else if access.region == regions::hp_sys_clkrst::REGION {
                let group0 = access.offset
                    == offset!(
                        oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::timergrp0_ctrl0::OFFSET
                    );
                Step::GroupClock(if group0 { 0 } else { 1 })
            } else if access.offset == offset!(wprotect::OFFSET) {
                Step::RtcKey(word)
            } else if access.offset == offset!(config1::OFFSET) {
                Step::RtcHold(word)
            } else if access.offset == offset!(config0::OFFSET) {
                use config0::*;
                Step::RtcConfig(
                    U32::<WDT_STG0_WIDTH>::field::<WDT_STG0_START>(word).get(),
                    bit::<WDT_EN_WIDTH, WDT_EN_START>(word),
                    bit::<WDT_FLASHBOOT_MOD_EN_WIDTH, WDT_FLASHBOOT_MOD_EN_START>(word),
                )
            } else if access.offset == offset!(feed::OFFSET) {
                Step::RtcFeed
            } else if access.offset == offset!(swd_wprotect::OFFSET) {
                Step::SuperKey(word)
            } else if access.offset == offset!(swd_config::OFFSET) {
                Step::SuperConfig
            } else {
                panic!("a store of no watchdog word: {:?}", access.offset)
            }
        })
        .collect()
}

/// A main watchdog's stop.
fn stop(group: u8) -> [Step; 4] {
    [
        Step::MainKey(group, UNLOCK),
        Step::MainConfig(group, false, false, false),
        Step::MainConfig(group, false, false, true),
        Step::MainKey(group, 0),
    ]
}

/// The RTC watchdog's arm with `word` its hold's word and `stage` its
/// stage 0's action, over the word `fill` the block held before: its
/// enable and flash boot protection are kept by the stage's store.
fn arm(word: u32, stage: u32, fill: u32) -> [Step; 6] {
    let found = fill != 0;
    [
        Step::RtcKey(UNLOCK),
        Step::RtcHold(word),
        Step::RtcConfig(stage, found, found),
        Step::RtcFeed,
        Step::RtcConfig(stage, true, false),
        Step::RtcKey(0),
    ]
}

/// The RTC reset's code in stage 0's field.
const RESET_RTC: u32 = 4;

/// The bootstrap's hold on s31-a's RC_SLOW: nine seconds of 151 755 Hz.
fn hold() -> Stage0Hold {
    stage0_hold(Hertz::new(151_755).expect("a rate"), Duration::from_secs(9))
        .expect("the word carries it")
}

#[test]
fn the_bootstrap_takes_over_arms_its_own_backstop_and_disarms_it_last() {
    let (log, memories) = journal(0);
    {
        let watchdogs = take_over(
            MainWatchdog::new(Watchdog::new(
                Block::hooked(&log, memories.timg0).expect("the words"),
            )),
            RtcWatchdog::new(LpWdt::new(
                Block::hooked(&log, memories.lp_wdt).expect("the words"),
            )),
            SuperWatchdog::new(LpWdtSwd::new(
                Block::hooked(&log, memories.lp_wdt).expect("the words"),
            )),
        );
        let taken = steps(&log);
        assert_eq!(
            taken[..3],
            [Step::SuperKey(UNLOCK), Step::SuperConfig, Step::SuperKey(0)]
        );
        assert_eq!(
            taken[3..],
            stop(0),
            "then group zero's stop, the RTC watchdog untouched"
        );
        let armed = watchdogs.arm(hold());
        assert_eq!(steps(&log)[7..], arm(1_365_795 >> 1, RESET_RTC, 0));
        armed.hand_off();
    }
    let all = steps(&log);
    assert_eq!(
        all[13..],
        [
            Step::RtcKey(UNLOCK),
            Step::RtcConfig(RESET_RTC, false, false),
            Step::RtcKey(0),
        ],
        "the hand-off's disarm is the last store"
    );
}

#[test]
fn the_runtime_runs_the_groups_then_stops_both_main_watchdogs_then_arms_the_rtc_watchdog() {
    for fill in [0, u32::MAX] {
        let (log, memories) = journal(fill);
        let mut group0 = TimerGroup0Clock::new(HpSysClkrstTimg0::new(
            Block::hooked(&log, memories.clkrst).expect("the words"),
        ));
        let group1 = TimerGroup1Clock::new(HpSysClkrstTimg1::new(
            Block::hooked(&log, memories.clkrst).expect("the words"),
        ));
        let mut main0 = MainWatchdog::new(Watchdog::new(
            Block::hooked(&log, memories.timg0).expect("the words"),
        ));
        let mut main1 = MainWatchdog::new(Watchdog::new(
            Block::hooked(&log, memories.timg1).expect("the words"),
        ));
        let rtc = RtcWatchdog::new(LpWdt::new(
            Block::hooked(&log, memories.lp_wdt).expect("the words"),
        ));
        let (_running, _armed) = arm_runtime(&mut group0, group1, &mut main0, &mut main1, rtc);
        let mut expected = std::vec![Step::GroupClock(0); 1];
        expected.extend([Step::GroupClock(1); 4]);
        expected.extend(stop(0));
        expected.extend(stop(1));
        expected.extend(arm(612_000, RESET_RTC, fill));
        assert_eq!(steps(&log), expected);
    }
}

#[test]
fn the_armed_rtc_watchdog_is_fed_every_period_while_its_task_is_polled() {
    use core::{
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
    };
    let (log, memories) = journal(0);
    let clock = oer_portable_time_model::VirtualClock::<1>::new();
    let armed = RtcWatchdog::new(LpWdt::new(
        Block::hooked(&log, memories.lp_wdt).expect("the words"),
    ))
    .arm(RUNTIME_HOLD, STAGE0);
    let mut feeding = pin!(feed_every(armed, &clock, RTC_WATCHDOG_FEED_PERIOD));
    let mut context = Context::from_waker(Waker::noop());
    let fed = [Step::RtcKey(UNLOCK), Step::RtcFeed, Step::RtcKey(0)];
    let since = |from: usize| steps(&log)[from..].to_vec();
    let armed = steps(&log).len();
    assert!(feeding.as_mut().poll(&mut context).is_pending());
    assert_eq!(since(armed), fed, "the first poll feeds");
    clock
        .advance(Duration::from_millis(999))
        .expect("the virtual clock advances");
    assert!(feeding.as_mut().poll(&mut context).is_pending());
    assert_eq!(since(armed).len(), 3, "no feed before the period");
    clock
        .advance(Duration::from_millis(1))
        .expect("the virtual clock advances");
    assert!(matches!(feeding.as_mut().poll(&mut context), Poll::Pending));
    assert_eq!(since(armed + 3), fed, "one feed per period");
}

#[test]
fn the_hold_is_the_timeout_s_ticks_at_the_measured_rate_halved() {
    let rate = |hz| Hertz::new(hz).expect("a rate");
    // s31-a's RC_SLOW: nine seconds are 1 365 795 ticks of 151 755 Hz.
    assert_eq!(
        stage0_hold(rate(151_755), Duration::from_secs(9)),
        Stage0Hold::of(SlowTicks::new(1_365_795))
    );
    // At the vendor's approximate rate it is the runtime's hold.
    assert_eq!(
        stage0_hold(rate(136_000), RTC_WATCHDOG_BUDGET),
        Some(RUNTIME_HOLD)
    );
    assert_eq!(
        Some(RUNTIME_HOLD),
        Stage0Hold::of(SlowTicks::new(1_224_000))
    );
    // A part of a tick rounds up: the reset never comes early.
    assert_eq!(
        stage0_hold(rate(3), Duration::from_micros(1_000_000 / 3 * 4 + 1)),
        Stage0Hold::of(SlowTicks::new(5))
    );
}

#[test]
fn a_hold_the_word_cannot_carry_is_refused() {
    assert_eq!(
        stage0_hold(
            Hertz::new(u32::MAX).expect("a rate"),
            Duration::from_secs(9)
        ),
        None
    );
}
