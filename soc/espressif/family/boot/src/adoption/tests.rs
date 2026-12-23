use super::*;
use std::vec;
#[path = "../../tests/support/adoption.rs"]
#[expect(
    dead_code,
    reason = "the staged runner uses the shared fake mapping events"
)]
mod support;
use oer_portable_time_values::Duration;
use support::{Log, Op, arm};

#[test]
fn adoption_preserves_order_owners_and_the_unarmed_window() {
    let log = Log::new(None);
    let ready = initialize(log.owners(), arm).unwrap();
    assert_eq!(ready.resources.id, 15);
    assert!(core::ptr::eq(ready.resources.log, &log));
    assert_eq!(ready.watchdogs.id, 0);
    assert_eq!(
        log.operations(),
        [
            Op::Cpu,
            Op::Console,
            Op::Cores,
            Op::Debug,
            Op::Arm,
            Op::Finish,
        ]
    );
    let events = log.events.borrow();
    let at = |wanted| events.iter().find(|(_, op)| *op == wanted).unwrap().0;
    assert_eq!(
        at(Op::Arm).checked_duration_since(at(Op::Console)),
        Some(Duration::from_micros(3))
    );
}

#[test]
fn refused_installation_stops_at_its_original_step_before_any_watchdog_write() {
    for (error, prefix) in [
        (InitError::ConsoleInstalled, vec![Op::Cpu, Op::Console]),
        (
            InitError::CoreControlInstalled,
            vec![Op::Cpu, Op::Console, Op::Cores],
        ),
        (
            InitError::DebugStatusPublished,
            vec![Op::Cpu, Op::Console, Op::Cores, Op::Debug],
        ),
    ] {
        let log = Log::new(Some(error));
        assert!(matches!(initialize(log.owners(), arm), Err(actual) if actual == error));
        assert_eq!(log.operations(), prefix);
    }
    assert_eq!(InitError::ConsoleInstalled.reason(), "console-installed");
    assert_eq!(
        InitError::CoreControlInstalled.reason(),
        "core-control-installed"
    );
}

#[test]
fn the_adoption_gives_the_integer_rate_and_fails_an_unsupported_cpu_clock() {
    struct Clock(CpuRate);
    impl CpuClock for Clock {
        fn sample(&self) -> CpuRate {
            self.0
        }
    }
    let rate = |hz| CpuHz::new(hz).expect("a test rate is nonzero");
    for hz in [40_000_000, 160_000_000, 320_000_000] {
        assert_eq!(
            adopt_cpu_clock(&Clock(CpuRate::Integer(rate(hz)))),
            Ok(rate(hz))
        );
    }
    for (unsupported, reason) in [
        (UnsupportedCpuClock::UnknownRate, "cpu-clock-rate-unknown"),
        (
            UnsupportedCpuClock::FractionalDivider,
            "cpu-clock-fractional",
        ),
    ] {
        assert_eq!(
            adopt_cpu_clock(&Clock(CpuRate::Unsupported(unsupported))),
            Err(unsupported)
        );
        assert_eq!(unsupported.reason(), reason);
    }
    assert_eq!(CpuHz::new(0), None);
}

#[test]
fn the_cpu_clock_s_owner_is_sampled_in_place_and_rests_in_the_output() {
    let log = Log::new(None);
    let owners = log.owners();
    let clock = owners.cpu_clock.id;
    let ready = initialize(owners, arm).ok();
    assert_eq!(ready.map(|ready| ready.cpu_clock.id), Some(clock));
    assert_eq!(log.operations().first(), Some(&Op::Cpu), "sampled first");
}

#[test]
fn an_unsupported_cpu_clock_stops_the_adoption_before_the_console() {
    let log = Log::new(None);
    assert_eq!(
        initialize(log.owners(), arm)
            .map(|ready| ready.cpu.get())
            .ok(),
        Some(160_000_000),
        "the adopted rate reaches the port's output"
    );
    let unsupported = CpuRate::Unsupported(UnsupportedCpuClock::UnknownRate);
    let log = Log {
        cpu: unsupported,
        ..Log::new(None)
    };
    let failure = InitError::CpuClock(UnsupportedCpuClock::UnknownRate);
    assert!(matches!(initialize(log.owners(), arm), Err(error) if error == failure));
    assert_eq!(
        log.operations(),
        [Op::Cpu],
        "nothing after the clock's sample"
    );
    assert_eq!(failure.reason(), "cpu-clock-rate-unknown");
}
