use super::*;
use crate::{PhyConfig, PhyState};

fn at(micros: u64) -> Instant {
    Instant::from_micros(micros)
}

#[test]
fn a_registered_state_never_tracked_is_due_at_once() {
    let state = PhyState::new(PhyConfig::production());
    assert_eq!(tracking_due(&state, at(0)), Tracking::Due);
}

#[test]
fn a_pass_is_due_once_more_than_the_period_has_passed() {
    let mut state = PhyState::new(PhyConfig::production());
    state.mark_tracked(at(5_000_000));
    assert_eq!(
        tracking_due(&state, at(5_000_000)),
        Tracking::NotBefore(at(6_000_000))
    );
    assert_eq!(
        tracking_due(&state, at(6_000_000)),
        Tracking::NotBefore(at(6_000_000)),
        "exactly the period is not more than it"
    );
    assert_eq!(tracking_due(&state, at(6_000_001)), Tracking::Due);
}

#[test]
fn an_instant_before_the_last_pass_waits_for_the_period() {
    let mut state = PhyState::new(PhyConfig::production());
    state.mark_tracked(at(5_000_000));
    assert_eq!(
        tracking_due(&state, at(1)),
        Tracking::NotBefore(at(6_000_000))
    );
}

/// A test's place, counting its stops.
fn place(stops: &core::cell::Cell<u8>) -> Counted<'_> {
    Counted {
        stops,
        state: PhyState::new(PhyConfig::production()),
    }
}

/// A guard over a test's place, as a registration makes it.
fn open<'p, 's>(place: &'p mut Counted<'s>) -> RfOpen<'p, Counted<'s>> {
    RfOpen(Core::new(place), crate::channel::REGISTRATION_CHANNEL, ())
}

/// A transition, as `close` makes it: the core moves, nothing stops.
fn closed<'p, 's>(open: RfOpen<'p, Counted<'s>>) -> RfClosed<'p, Counted<'s>> {
    let RfOpen(core, channel, ()) = open;
    RfClosed(core, channel)
}

/// A transition, as `wake` makes it.
fn woken<'p, 's>(closed: RfClosed<'p, Counted<'s>>) -> RfOpen<'p, Counted<'s>> {
    let RfClosed(core, channel) = closed;
    RfOpen(core, channel, ())
}

/// An operation that fails, as a close whose edge misses its bound: the
/// core it took is dropped.
fn failed_close<'p, 's>(open: RfOpen<'p, Counted<'s>>) -> Result<RfClosed<'p, Counted<'s>>, ()> {
    let RfOpen(_core, _, ()) = open;
    Err(())
}

#[test]
fn a_guard_let_go_takes_the_phy_down_once() {
    let stops = core::cell::Cell::new(0);
    let mut place = place(&stops);
    let guard = open(&mut place);
    assert_eq!(stops.get(), 0);
    drop(guard);
    assert_eq!(stops.get(), 1);
    // The place is free again once the guard ended: the next registration
    // borrows it.
    let closed = closed(open(&mut place));
    drop(closed);
    assert_eq!(stops.get(), 2, "from RF closed too");
}

#[test]
fn a_transition_takes_nothing_down() {
    let stops = core::cell::Cell::new(0);
    let mut place = place(&stops);
    let guard = woken(closed(woken(closed(open(&mut place)))));
    assert_eq!(stops.get(), 0);
    drop(guard);
    assert_eq!(stops.get(), 1);
}

#[test]
fn a_failure_inside_an_operation_takes_the_phy_down_once() {
    let stops = core::cell::Cell::new(0);
    let mut place = place(&stops);
    assert!(failed_close(open(&mut place)).is_err());
    assert_eq!(stops.get(), 1);
}

#[test]
fn the_last_pass_outlives_rf_closed() {
    let stops = core::cell::Cell::new(0);
    let mut place = place(&stops);
    let mut guard = open(&mut place);
    guard.0.parts().state_mut().mark_tracked(at(7));
    let closed = closed(guard);
    assert_eq!(closed.state().tracked_at(), Some(at(7)));
    let open = woken(closed);
    assert_eq!(open.state().tracked_at(), Some(at(7)));
}

#[test]
fn the_calibration_snapshot_is_the_live_state_s() {
    let stops = core::cell::Cell::new(0);
    let mut place = place(&stops);
    let mut open = open(&mut place);
    let before = open.calibration_snapshot();
    // A later write to the registered state is in the next snapshot: the
    // reading is of the state as it is, not of the registration's end.
    open.0.parts().state_mut().write_cold_results_for_tests(
        crate::calibration::cold::ColdResults::new(
            crate::analog::i2c::PhyRfInitParameterSnapshot::new(
                crate::analog::i2c::RcCalibration::of(45),
                0,
            ),
            [0; 3],
        ),
    );
    let after = open.calibration_snapshot();
    assert_ne!(after, before);
    assert_eq!(after, open.state().calibration_snapshot(open.channel()));
}

#[test]
fn the_record_is_read_through_either_guard_and_outlives_rf_closed() {
    use crate::record::{PhyRecord, Transaction, WaitSite};
    use oer_chips_esp32s31_hal::radio::phy::pbus::{ForceTest, PbusPath, PbusPoint, Selector};
    let stops = core::cell::Cell::new(0);
    let mut place = place(&stops);
    let mut guard = open(&mut place);
    assert_eq!(*guard.state().record(), PhyRecord::CLEAN);
    let command = ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0);
    guard
        .0
        .parts()
        .state_mut()
        .record_mut()
        .exhausted(WaitSite::WakePbusClear, Transaction::Pbus(command));
    let closed = closed(guard);
    assert_eq!(closed.state().record().count(), 1);
    let open = woken(closed);
    assert_eq!(
        open.state().record().last().map(|last| last.site),
        Some(WaitSite::WakePbusClear)
    );
}

/// `future` polled to its end: the guard's operations over a test's
/// parts end at their first poll.
fn ended<F: core::future::Future>(future: F) -> F::Output {
    let mut future = core::pin::pin!(future);
    let mut context = core::task::Context::from_waker(core::task::Waker::noop());
    match future.as_mut().poll(&mut context) {
        core::task::Poll::Ready(output) => output,
        core::task::Poll::Pending => panic!("a test's operation ends at its first poll"),
    }
}

/// Channel 14 at 20 MHz.
const FOURTEEN: crate::channel::ChannelRequest = crate::channel::ChannelRequest {
    frequency: crate::channel::CHANNEL_14,
    width: oer_chips_esp32s31_hal::radio::phy::frequency::PhyChannelWidth::Mhz20,
};

/// A test's place whose registration chose channel 14's option.
fn place_with_the_mic(stops: &core::cell::Cell<u8>) -> Counted<'_> {
    Counted {
        stops,
        state: PhyState::new(PhyConfig::production().with_channel_14_mic(crate::Channel14Mic::On)),
    }
}

/// A tuning that succeeds: the guard holds its channel, which the cap and
/// the snapshot read; channel 14 with its option capped.
#[test]
fn a_channel_tuned_is_the_guard_s_and_its_cap_and_snapshot_read_it() {
    let stops = core::cell::Cell::new(0);
    let mut place = place_with_the_mic(&stops);
    let open = open(&mut place);
    assert_eq!(open.channel(), crate::channel::REGISTRATION_CHANNEL);
    assert_eq!(open.channel_power_cap(), crate::PhyChannelPowerCap::None);
    assert_eq!(
        open.calibration_snapshot()
            .wifi
            .calibration_channel
            .number(),
        11
    );
    let tuned: Result<_, ()> = ended(open.tune(FOURTEEN, async |_, _, request| {
        assert_eq!(request, FOURTEEN);
        Ok(())
    }));
    let open = tuned.expect("the tuning ends");
    assert_eq!(open.channel(), FOURTEEN);
    assert_eq!(
        open.channel_power_cap(),
        crate::PhyChannelPowerCap::Channel14Mic
    );
    assert_eq!(
        open.calibration_snapshot()
            .wifi
            .calibration_channel
            .number(),
        14
    );
}

/// A tuning that fails drops the core: the PHY is taken down once, and no
/// guard is left on a channel the hardware does not hold; the place is
/// free for the next registration.
#[test]
fn a_failed_tuning_takes_the_phy_down() {
    let stops = core::cell::Cell::new(0);
    let mut place = place_with_the_mic(&stops);
    let failed =
        ended(open(&mut place).tune(FOURTEEN, async |_, _, _| Err("the tuning failed"))).err();
    assert_eq!(failed, Some("the tuning failed"));
    assert_eq!(stops.get(), 1);
    let again = open(&mut place);
    assert_eq!(again.channel(), crate::channel::REGISTRATION_CHANNEL);
    drop(again);
    assert_eq!(stops.get(), 2);
}

/// Close and wake carry the guard's channel: the wake is handed it, and
/// the open guard after it holds it.
#[test]
fn close_and_wake_carry_the_channel() {
    let stops = core::cell::Cell::new(0);
    let mut place = place_with_the_mic(&stops);
    let tuned: Result<_, ()> = ended(open(&mut place).tune(FOURTEEN, async |_, _, _| Ok(())));
    let closed = tuned
        .expect("the tuning ends")
        .close_with(|_, ()| Ok::<(), ()>(()))
        .expect("the close ends");
    assert_eq!(closed.channel(), FOURTEEN);
    assert_eq!(
        closed.channel_power_cap(),
        crate::PhyChannelPowerCap::Channel14Mic
    );
    let woken = ended(closed.wake_with(async |_, channel| {
        assert_eq!(channel, FOURTEEN);
        Ok::<(), ()>(())
    }))
    .expect("the wake ends");
    assert_eq!(woken.channel(), FOURTEEN);
    assert_eq!(
        woken
            .calibration_snapshot()
            .wifi
            .calibration_channel
            .number(),
        14
    );
    assert_eq!(stops.get(), 0);
}

/// A close or a wake that fails drops the core: the PHY is taken down
/// once.
#[test]
fn a_failed_close_or_wake_takes_the_phy_down() {
    let stops = core::cell::Cell::new(0);
    let mut place = place_with_the_mic(&stops);
    assert!(
        open(&mut place)
            .close_with(|_, ()| Err::<(), ()>(()))
            .is_err()
    );
    assert_eq!(stops.get(), 1);
    let closed = open(&mut place)
        .close_with(|_, ()| Ok::<(), ()>(()))
        .expect("the close ends");
    assert!(ended(closed.wake_with(async |_, _| Err::<(), ()>(()))).is_err());
    assert_eq!(stops.get(), 2);
}
