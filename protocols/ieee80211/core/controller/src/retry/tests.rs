use super::*;

const fn policy(attempts: Attempts, first: u32, longest: u32) -> RetryPolicyValues {
    RetryPolicyValues {
        attempts,
        first: NonZeroDuration::new(Duration::from_millis(first)).unwrap(),
        longest: Duration::from_millis(longest),
    }
}

const FIVE: Attempts = Attempts::AtMost(NonZeroU16::new(5).unwrap());

/// A pause doubles from the first to the longest, and stands there; behind the last attempt there is
/// none, and without a last one there always is.
#[test]
fn a_pause_doubles_to_the_longest_while_an_attempt_is_left() {
    let five = RetryPolicy::new(policy(FIVE, 250, 1_500)).unwrap();
    let endless = RetryPolicy::new(policy(Attempts::Endless, 250, 1_500)).unwrap();
    for (failures, pause) in [(1, 250), (2, 500), (3, 1_000), (4, 1_500)] {
        let pause = Some(Duration::from_millis(pause));
        assert_eq!(five.pause(Failures(failures)), pause, "{failures}");
        assert_eq!(endless.pause(Failures(failures)), pause, "{failures}");
    }
    assert_eq!(five.pause(Failures(5)), None);
    let longest = Some(Duration::from_millis(1_500));
    assert_eq!(endless.pause(Failures(u16::MAX).one_more()), longest);
    let far = RetryPolicyValues {
        attempts: Attempts::Endless,
        first: NonZeroDuration::constant::<{ u64::MAX / 2 + 1 }>(),
        longest: Duration::from_micros(u64::MAX),
    };
    let far = RetryPolicy::new(far).unwrap();
    assert_eq!(
        far.pause(Failures(2)),
        Some(Duration::from_micros(u64::MAX))
    );
}

#[test]
fn a_policys_longest_pause_is_the_first_at_least() {
    let refused = |first, longest| RetryPolicy::new(policy(FIVE, first, longest)).err();
    assert_eq!(refused(2, 1), Some(RetryPolicyError::LongestBelowFirst));
    assert_eq!(refused(1, 1), None);
}

/// What fails while its pause runs is the same failure; a role that ran has all its attempts again.
#[test]
fn one_failure_spends_one_attempt() {
    let two = policy(Attempts::AtMost(NonZeroU16::new(2).unwrap()), 10, 40);
    let two = RetryPolicy::new(two).unwrap();
    let at = |millis: u64| Instant::from_micros(millis * 1_000);
    let mut wish = Wish::up(());
    assert_eq!(
        wish.failed(at(0), On::Off, &two, None),
        Failed::Again(at(10))
    );
    assert_eq!(wish.failed(at(1), On::Off, &two, None), Failed::Counted);
    wish.is_due(at(9));
    assert_eq!(wish.deadline(), Some(at(10)));
    wish.is_due(at(10));
    assert_eq!(wish.deadline(), None);
    wish.runs();
    let own = Some(Duration::from_millis(3));
    assert_eq!(
        wish.failed(at(20), On::Off, &two, own),
        Failed::Again(at(23))
    );
    wish.is_due(at(23));
    assert_eq!(wish.failed(at(24), On::Off, &two, None), Failed::GivenUp);
    assert!(wish.is_down());
    assert_eq!(wish.failed(at(25), On::Off, &two, None), Failed::Counted);
}

/// No pause ends sooner than the radio's.
#[test]
fn a_pause_lasts_as_long_as_the_radios() {
    let policy = RetryPolicy::new(policy(Attempts::Endless, 10, 40)).unwrap();
    let at = |millis: u64| Instant::from_micros(millis * 1_000);
    for (radio, again) in [(5, 10), (10, 10), (30, 30)] {
        let on = On::Pauses(at(radio));
        let mut wish = Wish::up(());
        let failed = wish.failed(at(0), on, &policy, None);
        assert_eq!(failed, Failed::Again(at(again)));
    }
}
