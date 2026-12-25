use super::*;
#[path = "../../tests/support/adoption.rs"]
#[expect(
    dead_code,
    reason = "the staged runner uses the shared fake mapping events"
)]
mod support;
use support::{Log, Op, arm};

#[test]
fn the_words_of_a_reset_and_the_watchdog_come_before_what_can_refuse() {
    let log = Log::new();
    let ready = initialize(log.owners(), arm).unwrap();
    assert_eq!(ready.resources.id, 15);
    assert!(core::ptr::eq(ready.resources.log, &log));
    assert_eq!(ready.watchdogs.id, 0);
    assert_eq!(ready.cores.id, 13, "the installation's owner goes on");
    assert_eq!(
        log.operations(),
        [
            Op::Cores,
            Op::Arm,
            Op::Cpu,
            Op::Console,
            Op::Debug,
            Op::Finish,
        ]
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
    let rate = |hz| oer_portable_values_counter::Hertz::new(hz).expect("a test rate is nonzero");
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
}

#[test]
fn the_cpu_clock_is_sampled_once_and_its_rate_alone_is_handed_on() {
    let log = Log::new();
    let ready = initialize(log.owners(), arm).ok();
    let adopted = match log.cpu {
        CpuRate::Integer(rate) => Some(rate),
        CpuRate::Unsupported(_) => None,
    };
    assert_eq!(ready.map(|ready| ready.cpu), adopted);
    let sampled = log.operations().into_iter().filter(|op| *op == Op::Cpu);
    assert_eq!(sampled.count(), 1);
}

/// Without a rate no hold is right: the refusal comes with the words of a reset installed,
/// and nothing after it.
#[test]
fn without_the_slow_clock_s_rate_nothing_is_adopted() {
    let log = Log::new();
    let refused = initialize(log.owners(), |_| Err(NoSlowClock));
    assert!(matches!(refused, Err(Unadopted::SlowClock(NoSlowClock))));
    assert_eq!(log.operations(), [Op::Cores]);
}

#[test]
fn an_unsupported_cpu_clock_stops_the_adoption_with_its_watchdog_armed() {
    let log = Log::new();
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
        ..Log::new()
    };
    let failure = UnsupportedCpuClock::UnknownRate;
    assert!(
        matches!(initialize(log.owners(), arm), Err(Unadopted::CpuClock(error)) if error == failure)
    );
    assert_eq!(
        log.operations(),
        [Op::Cores, Op::Arm, Op::Cpu],
        "nothing after the clock's sample"
    );
    assert_eq!(failure.reason(), "cpu-clock-rate-unknown");
}
