//! The coexistence runtime leaves, against the generated accessors with literal
//! values, over words of zeros and of ones.

use oer_portable_machine_model::{JournalLog, OneBlock, Unmarked, compare_runs};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U32;

use super::{RxBeaconPriority, RxBeaconSpan};
use crate::tests::{Owners, owners};

type Log = JournalLog<OneBlock, Unmarked>;

/// `operation` makes the accesses `expected` makes, in its order.
fn same(operation: impl Fn(&mut Owners<'_>), expected: impl Fn(&mut Owners<'_>)) {
    for fill in [0, u32::MAX] {
        let over = |log: &mut Log, run: &dyn Fn(&mut Owners<'_>)| {
            log.fill(fill);
            run(&mut owners(log));
        };
        let parted = compare_runs(
            || OneBlock(&oer_ip_espressif_testing_words::MODEM_PWR),
            |log| over(log, &operation),
            |log| over(log, &expected),
        );
        assert_eq!(parted, None, "over {fill:#x}");
    }
}

#[test]
fn the_beacon_s_two_priorities_leave_the_wake_times_as_they_stand() {
    let (first, second) = (RxBeaconPriority::new(5), RxBeaconPriority::new(9));
    same(
        |registers| {
            registers
                .power
                .set_rx_beacon_pti(first.expect("a priority"), second.expect("a priority"));
        },
        |registers| {
            let runtime = &mut registers.power.words;
            runtime.modify_rx_beacon_pti(|w| {
                w.set_pti(U32::constant::<5>());
            });
            runtime.modify_beacon_and_twt_pti(|w| {
                w.set_beacon(U32::constant::<9>());
            });
        },
    );
}

/// The window lies in the low halfword; of the time its second octet.
#[test]
fn the_beacon_s_time_is_its_window_then_the_time_s_second_octet() {
    same(
        |registers| {
            let span = |micros| {
                RxBeaconSpan::new(Duration::from_micros(micros)).expect("sixteen bits hold it")
            };
            registers
                .power
                .set_rx_beacon_time(span(0x1234), span(0xcdef));
        },
        |registers| {
            let power = &mut registers.power;
            power.words.modify_rx_beacon_time_low(|w| {
                w.set_value(0x1234);
            });
            power.words.modify_rx_beacon_time_high(|w| {
                w.set_value(0xcd);
            });
        },
    );
}

#[test]
fn the_beacon_s_clear_asks_for_the_beacon_alone() {
    same(
        |registers| registers.power.clear_rx_beacon_pti(),
        |registers| {
            registers.power.words.modify_clear_request(|w| {
                w.set_rx_beacon();
            });
        },
    );
}
