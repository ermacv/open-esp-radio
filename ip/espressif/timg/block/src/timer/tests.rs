//! A timer's states over the journal: what each stores, and what of the
//! word it keeps.

use std::{vec, vec::Vec};

use oer_portable_machine_mmio::{Block, Host};
use oer_portable_machine_model::{AsWritten, Direction, JournalLog, Region, offset};
use oer_portable_values_address_space::Address;

use super::Divider;
use crate::registers::{
    InterruptEnable, SIZE, Timer0, Timer1,
    int_ena_timers::{self, T0IntEna},
    t0config::{self, TAlarmEn, TAutoreload, TEn, TIncrease},
    t1config,
};

/// Where the test's group lies: a base of no chip.
const GROUP: Region = match Region::new("group", Address::new(0x1000), SIZE) {
    Some(region) => region,
    None => panic!("the group lies in the address space"),
};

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

/// The accesses of `act` on a word that held ones: their directions, and
/// what each stored of the reserved bits and of the divider count's reset.
macro_rules! accesses {
    ($timer:ident, $config:ident, $act:expr) => {{
        let mut log = JournalLog::new(AsWritten);
        let memory = log.block(GROUP, u32::MAX);
        let mut timer = $timer::new(Block::hooked(&log, memory).expect("the words"));
        let act: fn(&mut $timer<_>) = $act;
        act(&mut timer);
        log.accesses()
            .into_iter()
            .map(|access| {
                assert_eq!(access.offset, offset!($config::OFFSET));
                (
                    access.direction,
                    access.value & $config::RESERVED == $config::RESERVED,
                    access.value & $config::T_DIVCNT_RST_MASK != 0,
                )
            })
            .collect::<Vec<_>>()
    }};
}

#[test]
fn a_state_is_one_read_and_one_store_which_keeps_the_reserved_bits() {
    let expected = |resets_the_divider| {
        [
            (Direction::Read, true, true),
            (Direction::Write, true, resets_the_divider),
        ]
    };
    assert_eq!(
        accesses!(Timer0, t0config, |timer| timer.stop(DIVIDER)),
        expected(true)
    );
    assert_eq!(
        accesses!(Timer0, t0config, |timer| timer.arm(DIVIDER)),
        expected(true)
    );
    // The running counter keeps its phase: its divider is not reset.
    assert_eq!(
        accesses!(Timer0, t0config, |timer| timer.enable_alarm(DIVIDER)),
        expected(false)
    );
    assert_eq!(
        accesses!(Timer1, t1config, |timer| timer.stop(DIVIDER)),
        expected(true)
    );
    assert_eq!(
        accesses!(Timer1, t1config, |timer| timer.arm(DIVIDER)),
        expected(true)
    );
    assert_eq!(
        accesses!(Timer1, t1config, |timer| timer.enable_alarm(DIVIDER)),
        expected(false)
    );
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
        assert_eq!(words[int_ena_timers::OFFSET / 4], fill & !7);
    }
}
