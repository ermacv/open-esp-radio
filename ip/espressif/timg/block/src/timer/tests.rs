//! A timer's states over the journal and over host memory.

use std::{vec, vec::Vec};

use oer_portable_machine_mmio::{Block, Host, hook::Hooked};
use oer_portable_machine_model::{JournalLog, OneBlock, compare_runs};

use super::Divider;
use crate::registers::{
    InterruptEnable, SIZE, Timer0, Timer1,
    int_ena_timers::T0IntEna,
    t0config::{self, TAlarmEn, TAutoreload, TEn, TIncrease},
    t1config,
};

/// The tests' instance of the block.
pub(crate) struct Unit;
impl oer_portable_machine_mmio::Instance for Unit {
    const BASE: usize = 0x1000;
    const BYTES: usize = SIZE;
}

type Log = JournalLog<OneBlock>;

/// A divider of neither end.
const DIVIDER: Divider = match Divider::new(40) {
    Some(divider) => divider,
    None => panic!("40 is a divider"),
};

fn words(fill: u32) -> Vec<u32> {
    vec![fill; SIZE / 4]
}

#[test]
fn a_state_gives_every_field_a_value_whatever_the_word_held() {
    // Up, one shot, by the caller's divider, in every state.
    let check = |words: &mut [u32], counts, alarm| {
        let config = Timer0::host(words).expect("the words").read_t0config();
        assert_eq!(config.t_en(), counts);
        assert_eq!(config.t_alarm_en(), alarm);
        assert_eq!(config.t_divider(), 40);
        assert_eq!(config.t_increase(), TIncrease::Increment);
        assert_eq!(config.t_autoreload(), TAutoreload::Disabled);
    };
    for fill in [0, u32::MAX, 0xa5a5_a5a5] {
        let mut words = words(fill);
        let act = |words: &mut [u32], act: fn(&mut Timer0<Host<'_>>)| {
            act(&mut Timer0::host(words).expect("the words"));
        };
        act(&mut words, |timer| timer.stop(DIVIDER));
        check(&mut words, TEn::Disabled, TAlarmEn::Disabled);
        act(&mut words, |timer| timer.arm(DIVIDER));
        check(&mut words, TEn::Enabled, TAlarmEn::Enabled);
        act(&mut words, |timer| timer.enable_alarm(DIVIDER));
        check(&mut words, TEn::Enabled, TAlarmEn::Enabled);
    }
}

/// `ours` makes the accesses of `expected`, over zeros and over ones.
fn same(ours: impl Fn(&Log), expected: impl Fn(&Log)) {
    for fill in [0, u32::MAX] {
        let parted = compare_runs(
            || OneBlock(&oer_ip_espressif_testing_words::TIMG),
            |log| {
                log.fill(fill);
                ours(log);
            },
            |log| {
                log.fill(fill);
                expected(log);
            },
        );
        assert_eq!(parted, None, "over {fill:#x}");
    }
}

/// Every state of a timer is one store of its whole configuration. The running counter keeps its phase: its
/// divider is not reset.
macro_rules! states {
    ($timer:ident, $config:ident, $store:ident) => {
        for (state, t_en, t_alarm_en, t_divcnt_rst) in [
            (
                (|timer| timer.stop(DIVIDER)) as fn(&mut $timer<Hooked<'_, Log, Unit>>),
                $config::TEn::Disabled,
                $config::TAlarmEn::Disabled,
                $config::TDivcntRst::Reset,
            ),
            (
                |timer| timer.arm(DIVIDER),
                $config::TEn::Enabled,
                $config::TAlarmEn::Enabled,
                $config::TDivcntRst::Reset,
            ),
            (
                |timer| timer.enable_alarm(DIVIDER),
                $config::TEn::Enabled,
                $config::TAlarmEn::Enabled,
                $config::TDivcntRst::NoEffect,
            ),
        ] {
            same(
                |log| state(&mut $timer::new(Block::hooked_at(log, Unit))),
                |log| {
                    $timer::new(Block::hooked_at(log, Unit)).$store($config::Whole {
                        t_alarm_en,
                        t_divcnt_rst,
                        t_divider: 40,
                        t_autoreload: $config::TAutoreload::Disabled,
                        t_increase: $config::TIncrease::Increment,
                        t_en,
                    });
                },
            );
        }
    };
}

#[test]
fn a_state_is_one_store_of_every_field() {
    states!(Timer0, t0config, store_t0config);
    states!(Timer1, t1config, store_t1config);
}

#[test]
fn a_divider_is_2_to_65536_and_the_last_is_stored_as_zero() {
    for refused in [0, 1, 65_537, u32::MAX] {
        assert_eq!(Divider::new(refused), None);
    }
    for (cycles, stored) in [(2, 2), (65_535, 65_535), (65_536, 0)] {
        let mut words = words(0);
        let divider = Divider::new(cycles).expect("the divider is one");
        Timer0::host(&mut words).expect("the words").stop(divider);
        let timer = Timer0::host(&mut words).expect("the words");
        assert_eq!(timer.read_t0config().t_divider(), stored);
    }
}

/// What an earlier stage left in the other lanes goes, and the reserved bits stay.
#[test]
fn the_enable_word_has_timer_0_s_lane_alone_or_none() {
    for fill in [0, u32::MAX] {
        let mut words = words(fill);
        let mut enable = InterruptEnable::host(&mut words).expect("the words");
        let lanes = |enable: &InterruptEnable<_>| {
            let word = enable.read_int_ena_timers();
            (word.t0_int_ena(), word.t1_int_ena(), word.wdt_int_ena())
        };
        enable.enable_timer0();
        assert_eq!(lanes(&enable), (T0IntEna::Enabled, false, false));
        enable.mask();
        assert_eq!(lanes(&enable), (T0IntEna::Disabled, false, false));
    }
    same(
        |log| InterruptEnable::new(Block::hooked_at(log, Unit)).mask(),
        |log| {
            InterruptEnable::new(Block::hooked_at(log, Unit)).modify_int_ena_timers(|w| {
                w.set_t0_int_ena(T0IntEna::Disabled)
                    .clear_t1_int_ena()
                    .clear_wdt_int_ena();
            });
        },
    );
}
