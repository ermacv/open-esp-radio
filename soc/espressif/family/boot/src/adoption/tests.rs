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
        [Op::Cores, Op::Arm, Op::Console, Op::Debug, Op::Finish,]
    );
}

/// Without a rate no hold is right: the refusal comes with the words of a reset installed,
/// and nothing after it.
#[test]
fn without_the_slow_clock_s_rate_nothing_is_adopted() {
    let log = Log::new();
    let refused = initialize(log.owners(), |_| Err(NoSlowClock));
    assert!(matches!(refused, Err(NoSlowClock)));
    assert_eq!(log.operations(), [Op::Cores]);
}
