use super::*;

/// To have all under the port taken down.
struct Right;

const fn of(count: u8) -> NonZeroU8 {
    NonZeroU8::new(count).unwrap()
}

const VALUES: RadioPolicyValues = RadioPolicyValues {
    most: of(4),
    pause: Duration::from_millis(100),
    down_from: of(3),
    quiet: NonZeroDuration::constant::<1_000_000>(),
};
static POLICY: RadioPolicy = match RadioPolicy::new(VALUES) {
    Ok(policy) => policy,
    Err(_) => panic!("the values are a policy"),
};

const fn at(millis: u64) -> Instant {
    Instant::from_micros(millis * 1_000)
}

/// Behind each failure there is the pause, from the third on with the taking down, and the fourth in a row is
/// the last. The next one is the first of another row.
#[test]
fn a_row_of_failures_comes_to_its_end() {
    let mut failing = Failing::new(&POLICY, Right);
    for (now, takes_down) in [(0, false), (200, false), (400, true)] {
        assert_eq!(failing.failed(at(now)), Verdict::Again(at(now + 100)));
        assert_eq!(failing.holds(), Some(at(now + 100)));
        let right = failing.goes_down();
        assert_eq!(right.is_some(), takes_down, "{now}");
        assert!(failing.goes_down().is_none(), "it is asked once");
        // The pause ends behind the taking down, however long that lasts.
        if let Some(right) = right {
            assert!(failing.gives().is_none(), "it is out");
            failing.due(at(now + 150));
            assert_eq!(failing.holds(), Some(at(now + 100)));
            assert_eq!(failing.deadline(), None);
            failing.is_down(right);
        }
        assert_eq!(failing.deadline(), Some(at(now + 100)));
        failing.due(at(now + 99));
        assert!(failing.holds().is_some());
        failing.due(at(now + 100));
        assert_eq!((failing.holds(), failing.deadline()), (None, None));
    }
    assert_eq!(failing.failed(at(600)), Verdict::Off);
    let right = failing
        .goes_down()
        .expect("it goes down behind the last one");
    failing.is_down(right);
    failing.due(at(600));
    assert_eq!(failing.holds(), None, "it has no pause to wait for");
    assert_eq!(failing.failed(at(700)), Verdict::Again(at(800)));
    assert!(failing.goes_down().is_none(), "it is the first of its row");
    assert!(failing.gives().is_some(), "and gives the right back");
}

/// A run ends the row by lasting or by ending as it was asked, and no other does, however long the radio was off
/// between two.
#[test]
fn a_run_that_lasted_ends_the_row() {
    let third = |between: fn(&mut Failing<Right>)| {
        let mut failing = Failing::new(&POLICY, Right);
        let _ = failing.failed(at(0));
        let _ = failing.failed(at(200));
        between(&mut failing);
        let _ = failing.failed(at(60_000));
        failing.goes_down().is_some()
    };
    assert!(third(|_| {}));
    assert!(third(|failing| failing.started(at(59_001))));
    assert!(!third(|failing| failing.started(at(59_000))));
    assert!(!third(|failing| {
        failing.started(at(59_500));
        failing.halted();
    }));
}

#[test]
fn a_policy_takes_down_no_later_than_behind_its_last_failure() {
    let values = |down_from| RadioPolicyValues {
        down_from: of(down_from),
        ..VALUES
    };
    assert!(RadioPolicy::new(values(4)).is_ok());
    assert_eq!(
        RadioPolicy::new(values(5)),
        Err(RadioPolicyError::DownBehindTheLast)
    );
}
