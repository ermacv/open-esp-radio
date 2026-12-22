use super::*;
use crate::{PhyConfig, PhyState};

fn at(micros: u64) -> Instant {
    Instant::from_micros(micros)
}

#[test]
fn a_registered_state_never_tracked_is_due_at_once() {
    let state = PhyState::new(PhyConfig::production());
    assert_eq!(tracking_due(&state, at(0), TRACKING_PERIOD), Tracking::Due);
}

#[test]
fn a_pass_is_due_once_more_than_the_period_has_passed() {
    let mut state = PhyState::new(PhyConfig::production());
    state.mark_tracked(at(5_000_000));
    assert_eq!(
        tracking_due(&state, at(5_000_000), TRACKING_PERIOD),
        Tracking::NotBefore(at(6_000_000))
    );
    assert_eq!(
        tracking_due(&state, at(6_000_000), TRACKING_PERIOD),
        Tracking::NotBefore(at(6_000_000)),
        "exactly the period is not more than it"
    );
    assert_eq!(
        tracking_due(&state, at(6_000_001), TRACKING_PERIOD),
        Tracking::Due
    );
}

#[test]
fn an_instant_before_the_last_pass_waits_for_the_period() {
    let mut state = PhyState::new(PhyConfig::production());
    state.mark_tracked(at(5_000_000));
    assert_eq!(
        tracking_due(&state, at(1), TRACKING_PERIOD),
        Tracking::NotBefore(at(6_000_000))
    );
}
