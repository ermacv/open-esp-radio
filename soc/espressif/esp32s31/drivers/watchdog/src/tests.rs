//! The bootstrap's and the runtime's watchdog steps over the register
//! journal, the words answered as written: each test reads the order of
//! the stores, block by block and word by word, from the journal.

use oer_soc_espressif_esp32s31_pac::instances;
use std::vec::Vec;

use oer_ip_espressif_rtc_wdt_block::registers::{
    SuperWatchdog as SuperWords, Watchdog as RtcWords,
};
use oer_ip_espressif_timg_block::registers::{Watchdog, wdtwprotect::WdtWkey};
use oer_portable_machine_mmio::{Block, Instance, hook::Hooked};
use oer_portable_machine_model::{JournalLog, Probe};
use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::{HpSysClkrstTimg0, HpSysClkrstTimg1};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

use super::*;

type Log = JournalLog<FromFacts>;

/// The key both kinds of watchdog take.
const UNLOCK: u32 = WdtWkey::Unlock.bits().get();

/// A journal whose every word is `fill`.
fn journal(fill: u32) -> Log {
    let log = JournalLog::new(FromFacts);
    log.fill(fill);
    log
}

/// A store, by its block's watchdog or word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    /// A main watchdog's key word, by its group.
    MainKey(u8, u32),
    /// A main watchdog's configuration word, by its group: the enable and
    /// the flash boot protection as stored. That the second of a stop latches is asked by the unit's tests.
    MainConfig(u8, bool, bool),
    /// A timer group's clock word, by its group.
    GroupClock(u8),
    RtcKey(u32),
    RtcHold(u32),
    RtcNextHold(u32),
    /// The RTC watchdog's configuration word: the actions of stages 0 and 1,
    /// the enable and the flash boot protection as stored.
    RtcConfig([u32; 2], bool, bool),
    RtcFeed,
    SuperKey(u32),
    SuperConfig,
}

type At<'p, I> = Hooked<'p, Probe, I>;

fn main_key<I: Instance>(at: &Probe) -> u32 {
    Watchdog::<At<'_, I>>::new(Block::hooked(at))
        .read_wdtwprotect()
        .wdt_wkey()
}

fn main_config<I: Instance>(at: &Probe) -> (bool, bool) {
    let word = Watchdog::<At<'_, I>>::new(Block::hooked(at)).read_wdtconfig0();
    (word.wdt_en(), word.wdt_flashboot_mod_en())
}

fn rtc(at: &Probe) -> RtcWords<At<'_, instances::LpWdt>> {
    RtcWords::new(Block::hooked(at))
}

fn swd(at: &Probe) -> SuperWords<At<'_, instances::LpWdt>> {
    SuperWords::new(Block::hooked(at))
}

fn steps(log: &Log) -> Vec<Step> {
    let told = log.told(&[
        |at| Step::MainKey(0, main_key::<instances::Timg0>(at)),
        |at| Step::MainKey(1, main_key::<instances::Timg1>(at)),
        |at| {
            let (enabled, flash_boot) = main_config::<instances::Timg0>(at);
            Step::MainConfig(0, enabled, flash_boot)
        },
        |at| {
            let (enabled, flash_boot) = main_config::<instances::Timg1>(at);
            Step::MainConfig(1, enabled, flash_boot)
        },
        |at| {
            HpSysClkrstTimg0::<At<'_, instances::HpSysClkrst>>::new(Block::hooked(at))
                .read_timergrp0_ctrl0();
            Step::GroupClock(0)
        },
        |at| {
            HpSysClkrstTimg1::<At<'_, instances::HpSysClkrst>>::new(Block::hooked(at))
                .read_timergrp1_ctrl0();
            Step::GroupClock(1)
        },
        |at| Step::RtcKey(rtc(at).read_wprotect().wdt_wkey()),
        |at| Step::RtcHold(rtc(at).read_config1().wdt_stg0_hold()),
        |at| Step::RtcNextHold(rtc(at).read_config2().wdt_stg1_hold()),
        |at| {
            let word = rtc(at).read_config0();
            Step::RtcConfig(
                [word.wdt_stg0().get(), word.wdt_stg1().get()],
                word.wdt_en(),
                word.wdt_flashboot_mod_en(),
            )
        },
        |at| {
            rtc(at).trigger_feed_feed();
            Step::RtcFeed
        },
        |at| Step::SuperKey(swd(at).read_swd_wprotect().swd_wkey()),
        |at| {
            swd(at).read_swd_config();
            Step::SuperConfig
        },
    ]);
    told.into_iter().map(|(_, step)| step).collect()
}

/// A main watchdog's stop.
fn stop(group: u8) -> [Step; 4] {
    [
        Step::MainKey(group, UNLOCK),
        Step::MainConfig(group, false, false),
        Step::MainConfig(group, false, false),
        Step::MainKey(group, 0),
    ]
}

/// The RTC watchdog's arm with `word` its hold's word, `next` stage 1's
/// where it has one and `stages` both actions, over the word `fill` the
/// block held before: its enable and flash boot protection are kept by the
/// stages' store.
fn arm(word: u32, next: Option<u32>, stages: [u32; 2], fill: u32) -> Vec<Step> {
    let found = fill != 0;
    let mut steps = std::vec![Step::RtcKey(UNLOCK), Step::RtcHold(word)];
    steps.extend(next.map(Step::RtcNextHold));
    steps.extend([
        Step::RtcConfig(stages, found, found),
        Step::RtcFeed,
        Step::RtcConfig(stages, true, false),
        Step::RtcKey(0),
    ]);
    steps
}

/// The codes of a stage's action: none, the HP system's reset, the RTC
/// domain's.
const OFF: u32 = 0;
const RESET_SYSTEM: u32 = 3;
const RESET_RTC: u32 = 4;

/// The bootstrap's hold on s31-a's RC_SLOW: nine seconds of 151 755 Hz.
fn hold() -> Stage0Hold {
    stage0_hold(Hertz::new(151_755).expect("a rate"), Duration::from_secs(9))
        .expect("the word carries it")
}

/// The runtime's holds on the same clock.
fn holds() -> Holds {
    Holds::at(Hertz::new(151_755).expect("a rate")).expect("the words carry them")
}

#[test]
fn the_bootstrap_takes_over_arms_its_own_backstop_and_hands_it_on_fed() {
    let log = journal(0);
    {
        let watchdogs = take_over(
            TimerGroup0Clock::new(HpSysClkrstTimg0::new(Block::hooked_at(
                &log,
                instances::HpSysClkrst,
            ))),
            ShutWatchdog::new(Watchdog::new(Block::hooked_at(&log, instances::Timg0))),
            RtcWatchdog::new(RtcWords::new(Block::hooked_at(&log, instances::LpWdt))),
            SuperWatchdog::new(SuperWords::new(Block::hooked_at(&log, instances::LpWdt))),
        );
        let taken = steps(&log);
        assert_eq!(
            taken[..3],
            [Step::SuperKey(UNLOCK), Step::SuperConfig, Step::SuperKey(0)]
        );
        assert_eq!(
            taken[3],
            Step::GroupClock(0),
            "then group zero's bus clock, before a word of the group"
        );
        assert_eq!(
            taken[4..],
            stop(0),
            "then its stop, the RTC watchdog untouched"
        );
        let armed = watchdogs.arm(hold());
        assert_eq!(
            steps(&log)[8..9],
            [Step::GroupClock(0)],
            "the group is shut behind its last use"
        );
        assert_eq!(
            steps(&log)[9..],
            arm(1_365_795 >> 1, None, [RESET_RTC, OFF], 0)
        );
        armed.hand_off();
    }
    let all = steps(&log);
    assert_eq!(
        all[15..],
        [Step::RtcKey(UNLOCK), Step::RtcFeed, Step::RtcKey(0)],
        "the hand-off's feed is the last store, and the watchdog stays armed"
    );
}

#[test]
fn a_reset_that_is_asked_for_is_the_wide_one_after_the_short_hold() {
    let log = journal(0);
    let _resets = reset_all(RtcWatchdog::new(RtcWords::new(Block::hooked_at(
        &log,
        instances::LpWdt,
    ))));
    // The word halves the ticks.
    assert_eq!(steps(&log), arm(2_000, None, [RESET_RTC, OFF], 0));
}

#[test]
fn the_runtime_stops_each_main_watchdog_in_its_open_group_and_arms_the_rtc_watchdog_last() {
    let one = arm(1_365_795 >> 1, None, [RESET_RTC, OFF], 0);
    // Four seconds, which the hardware does not double.
    let two = |fill| {
        arm(
            1_365_795 >> 1,
            Some(607_020),
            [RESET_SYSTEM, RESET_RTC],
            fill,
        )
    };
    for (fill, hang, armed) in [
        (0, HangReset::SystemThenRtc, two(0)),
        (u32::MAX, HangReset::SystemThenRtc, two(u32::MAX)),
        (0, HangReset::Rtc, one),
        // A second stage found on is off.
        (
            u32::MAX,
            HangReset::Rtc,
            arm(1_365_795 >> 1, None, [RESET_RTC, OFF], u32::MAX),
        ),
    ] {
        let log = journal(fill);
        let mut group0 = TimerGroup0Clock::new(HpSysClkrstTimg0::new(Block::hooked_at(
            &log,
            instances::HpSysClkrst,
        )));
        let group1 = TimerGroup1Found::new(HpSysClkrstTimg1::new(Block::hooked_at(
            &log,
            instances::HpSysClkrst,
        )));
        let mut main0 = ShutWatchdog::new(Watchdog::new(Block::hooked_at(&log, instances::Timg0)));
        let mut main1 = ShutWatchdog::new(Watchdog::new(Block::hooked_at(&log, instances::Timg1)));
        let rtc = RtcWatchdog::new(RtcWords::new(Block::hooked_at(&log, instances::LpWdt)));
        let (_group1, _armed) = arm_runtime(
            &mut group0,
            group1,
            &mut main0,
            &mut main1,
            rtc,
            holds(),
            hang,
        );
        let mut expected = std::vec![Step::GroupClock(0); 1];
        expected.extend(stop(0));
        expected.push(Step::GroupClock(0));
        expected.extend([Step::GroupClock(1); 4]);
        expected.extend(stop(1));
        expected.push(Step::GroupClock(1));
        expected.extend(armed);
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
    let log = journal(0);
    let clock = oer_portable_time_model::VirtualClock::<1>::new();
    let armed = super::arm(
        RtcWatchdog::new(RtcWords::new(Block::hooked_at(&log, instances::LpWdt))),
        holds(),
        HangReset::Rtc,
    );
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
    assert_eq!(Holds::at(Hertz::new(u32::MAX).expect("a rate")), None);
}
