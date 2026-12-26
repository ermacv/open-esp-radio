use super::*;
use oer_portable_time_contracts_clock::Clock;
type VirtualClock = oer_portable_time_model::VirtualClock<8>;

fn request(
    tid: u8,
    timeout: oer_protocols_ieee80211_wire::block_ack::frame::BlockAckTimeout,
) -> RxAddbaRequest {
    RxAddbaRequest::from_action(BlockAckAction::AddbaRequest {
        dialog_token: DialogToken::new(17),
        parameters: oer_protocols_ieee80211_wire::block_ack::frame::AddbaParameters::new(
            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckPolicy::Immediate,
            oer_protocols_ieee80211_wire::block_ack::frame::AmsduSupport::Supported,
            Tid::new(tid).unwrap(),
            oer_protocols_ieee80211_wire::block_ack::frame::BufferSize::Window(
                oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<64>(),
            ),
        ),
        timeout,
        starting_sequence: SequenceNumber::new(4094).unwrap(),
    })
    .unwrap()
}

fn session(clock: &VirtualClock, timeout: u16) -> RxBlockAckSession<8, 8> {
    let negotiation = RxBlockAckNegotiation::<8>::request(
        request(
            0,
            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckTimeout::of(
                oer_protocols_ieee80211_wire::tsf::TimeUnits::new(timeout),
            ),
        ),
        AmsduInAmpdu::Delivered,
        clock.now(),
    )
    .unwrap();
    RxBlockAckSession::activate(negotiation)
}

fn frame(sequence: u16, slot: u8) -> RxReorderMpdu {
    RxReorderMpdu {
        sequence: SequenceNumber::new(sequence).unwrap(),
        slot,
    }
}

/// What one operation of a session released, by slots, and what it did.
type Released<T> = (T, std::vec::Vec<u8>);

/// `operation` with what it releases in a list.
fn listed<T>(operation: impl FnOnce(&mut dyn FnMut(RxReorderMpdu)) -> T) -> Released<T> {
    let mut slots = std::vec::Vec::new();
    let done = operation(&mut |mpdu| slots.push(mpdu.slot));
    (done, slots)
}

fn ingest(
    receiver: &mut RxBlockAckSession<8, 8>,
    now: Instant,
    frame: RxReorderMpdu,
    gap: Duration,
) -> Result<Released<RxReorderMoved>, RxBlockAckError> {
    let admitted = receiver.admit(now, frame, gap)?;
    Ok(listed(|out| admitted.take(Stay::Allowed, out)))
}

#[test]
fn acceptance_is_bounded_by_the_frame_pool_and_preserves_dialog_and_amsdu() {
    let clock = VirtualClock::new();
    let negotiation = RxBlockAckNegotiation::<8>::request(
        request(
            3,
            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckTimeout::NEVER,
        ),
        AmsduInAmpdu::Delivered,
        clock.now(),
    )
    .unwrap();
    let response = negotiation.response();
    assert_eq!(response.status, AddbaStatus::Success);
    assert_eq!(
        response.window,
        oer_protocols_ieee80211_wire::block_ack::frame::BufferSize::Window(
            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<8>()
        )
    );
    assert_eq!(response.dialog_token, DialogToken::new(17));
    assert_eq!(response.tid, Tid::constant::<3>());
    assert_eq!(response.amsdu, AmsduSupport::Supported);
    assert!(matches!(
        oer_protocols_ieee80211_wire::block_ack::frame::parse_block_ack_action(
            &response.encode()
        ),
        Some(BlockAckAction::AddbaResponse {
            dialog_token,
            status: oer_protocols_ieee80211_wire::status::StatusCode::SUCCESS,
            parameters,
            ..
        }) if dialog_token == DialogToken::new(17)
            && (parameters.tid(), parameters.buffer_size(), parameters.amsdu_support()) == (Tid::constant::<3>(), oer_protocols_ieee80211_wire::block_ack::frame::BufferSize::Window(oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<8>()), AmsduSupport::Supported)
    ));
}

#[test]
fn amsdus_are_granted_only_when_requested_and_the_backend_delivers_them() {
    let clock = VirtualClock::new();
    let mut without = request(
        0,
        oer_protocols_ieee80211_wire::block_ack::frame::BlockAckTimeout::NEVER,
    );
    without.amsdu = AmsduSupport::NotSupported;
    for (request, delivers, granted) in [
        (
            request(
                0,
                oer_protocols_ieee80211_wire::block_ack::frame::BlockAckTimeout::NEVER,
            ),
            AmsduInAmpdu::Delivered,
            AmsduSupport::Supported,
        ),
        (
            request(
                0,
                oer_protocols_ieee80211_wire::block_ack::frame::BlockAckTimeout::NEVER,
            ),
            AmsduInAmpdu::NotDelivered,
            AmsduSupport::NotSupported,
        ),
        (without, AmsduInAmpdu::Delivered, AmsduSupport::NotSupported),
        (
            without,
            AmsduInAmpdu::NotDelivered,
            AmsduSupport::NotSupported,
        ),
    ] {
        let negotiation =
            RxBlockAckNegotiation::<8>::request(request, delivers, clock.now()).unwrap();
        assert_eq!(negotiation.response().status, AddbaStatus::Success);
        assert_eq!(negotiation.response().amsdu, granted);
        assert!(matches!(
            oer_protocols_ieee80211_wire::block_ack::frame::parse_block_ack_action(
                &negotiation.response().encode()
            ),
            Some(BlockAckAction::AddbaResponse { parameters, .. }) if parameters.amsdu_support() == granted
        ));
        // A retried identical request repeats the same grant; the session
        // compares what was requested, not what was granted.
        let receiver: RxBlockAckSession<8, 8> = RxBlockAckSession::activate(negotiation);
        let repeated = receiver.repeated_request(request).unwrap();
        assert_eq!(repeated.status, AddbaStatus::Success);
        assert_eq!(repeated.amsdu, granted);
    }
}

#[test]
fn a_zero_request_window_uses_the_ht_default_bounded_by_the_widest_granted() {
    let clock = VirtualClock::new();
    let mut request = request(
        0,
        oer_protocols_ieee80211_wire::block_ack::frame::BlockAckTimeout::NEVER,
    );
    request.window = oer_protocols_ieee80211_wire::block_ack::frame::BufferSize::Unnamed;
    let accepted =
        RxBlockAckNegotiation::<7>::request(request, AmsduInAmpdu::Delivered, clock.now()).unwrap();
    assert_eq!(
        accepted.response().window,
        oer_protocols_ieee80211_wire::block_ack::frame::BufferSize::Window(
            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<7>()
        )
    );
}

#[test]
fn unsupported_parameters_have_explicit_responses() {
    let clock = VirtualClock::new();
    let mut delayed = request(
        0,
        oer_protocols_ieee80211_wire::block_ack::frame::BlockAckTimeout::NEVER,
    );
    delayed.policy = BlockAckPolicy::Delayed;
    let response =
        RxBlockAckNegotiation::<8>::request(delayed, AmsduInAmpdu::Delivered, clock.now())
            .err()
            .unwrap();
    assert_eq!(response.status, AddbaStatus::RequestDeclined);
    assert_eq!(response.dialog_token, DialogToken::new(17));
    assert_eq!(response.tid, delayed.tid);
}

/// Where the window goes for a frame that lies behind it, by the frame's age
/// and how it came: a window of eight, negotiated from 4094.
#[test]
fn a_window_goes_to_a_newer_frame_and_by_the_vendors_rule_to_an_unnumbered_one() {
    use Age::{Newest, Unknown};
    use Carried::{Aggregate, Alone, HeAggregate};
    let clock = VirtualClock::new();
    let at = |value| SequenceNumber::new(value).unwrap();
    let arrival = |sequence, age, carried| Arrival {
        sequence: at(sequence),
        age,
        carried,
    };
    // Behind the negotiated start: at the frame, but of an older format's
    // aggregate so that the window ends at it.
    for (age, carried, start) in [
        (Newest, Alone, 4000),
        (Newest, Aggregate, 4000),
        (Newest, HeAggregate, 4000),
        (Unknown, Alone, 4000),
        (Unknown, Aggregate, 4000 - 7),
        (Unknown, HeAggregate, 4000),
    ] {
        let mut fresh = session(&clock, 0);
        assert_eq!(
            fresh.arrives(arrival(4000, age, carried)),
            Some(at(start)),
            "{age:?} {carried:?}"
        );
        // Within the window or ahead of it nothing is wrong.
        let mut fresh = session(&clock, 0);
        assert_eq!(fresh.arrives(arrival(4094, age, carried)), None);
        assert_eq!(fresh.arrives(arrival(900, age, carried)), None);
    }
    // Moved past the negotiated start, the older format's goes back to it.
    let mut moved = session(&clock, 0);
    let gap = Duration::from_micros(1);
    let _ = moved
        .block_ack_request(clock.now(), at(100), gap, |_| {})
        .unwrap();
    assert_eq!(
        moved.arrives(arrival(3, Unknown, Aggregate)),
        Some(at(4094))
    );
    // One frame in an aggregate, in its place or not, and an unnumbered
    // frame behind the window is an old one, however it comes. One that came
    // alone ends nothing.
    for (first, after) in [(Alone, Some(at(4000))), (Aggregate, None)] {
        let mut begun = session(&clock, 0);
        assert_eq!(begun.arrives(arrival(4094, Unknown, first)), None);
        assert_eq!(begun.arrives(arrival(4000, Unknown, Alone)), after);
        assert_eq!(
            begun.arrives(arrival(4000, Newest, Alone)),
            Some(at(4000)),
            "a number speaks at any time"
        );
    }
}

/// A window begun anew releases what it held in order and closes its hole.
#[test]
fn a_restarted_window_holds_nothing_and_waits_for_nothing() {
    let clock = VirtualClock::new();
    let mut receiver = session(&clock, 0);
    let gap = Duration::from_micros(10);
    for (sequence, slot) in [(1, 3), (4095, 1)] {
        ingest(&mut receiver, clock.now(), frame(sequence, slot), gap).unwrap();
    }
    assert!(receiver.hole().is_some());
    let start = SequenceNumber::new(50).unwrap();
    assert_eq!(listed(|out| receiver.restart(start, out)).1, [1, 3]);
    assert_eq!(receiver.hole(), None);
    assert_eq!(
        receiver.pass(clock.now(), frame(50, 1).sequence, gap),
        Ok(Passage::AtOnce)
    );
    // Behind a hole, so that it takes a slot: one of the old window's is free again.
    let moved = ingest(&mut receiver, clock.now(), frame(52, 1), gap)
        .unwrap()
        .0;
    assert_eq!(moved.received, crate::block_ack::Received::Buffered);
    assert_eq!(
        receiver.response().status,
        AddbaStatus::Success,
        "the agreement is the same"
    );
}

#[test]
fn reorder_wraparound_duplicate_and_stop_return_each_owner_once() {
    let clock = VirtualClock::new();
    let mut receiver = session(&clock, 0);
    let gap = Duration::from_millis(100);
    assert!(
        ingest(&mut receiver, clock.now(), frame(0, 0), gap)
            .unwrap()
            .0
            .received
            == crate::block_ack::Received::Buffered
    );
    assert!(
        ingest(&mut receiver, clock.now(), frame(4095, 1), gap)
            .unwrap()
            .0
            .received
            == crate::block_ack::Received::Buffered
    );
    assert!(matches!(
        ingest(&mut receiver, clock.now(), frame(0, 2), gap),
        Err(RxBlockAckError::Reorder(RxReorderError::DuplicateSequence(
            _
        )))
    ));
    let release = ingest(&mut receiver, clock.now(), frame(4094, 3), gap).unwrap();
    assert_eq!(release.1, [3, 1, 0]);
    ingest(&mut receiver, clock.now(), frame(3, 4), gap).unwrap();
    let release = listed(|out| receiver.stop(out));
    assert_eq!(release.1, [4]);
}

#[test]
fn a_hole_expires_even_with_continuous_out_of_order_rx() {
    let clock = VirtualClock::new();
    let mut receiver = session(&clock, 0);
    let gap = Duration::from_millis(100);
    ingest(&mut receiver, clock.now(), frame(4095, 1), gap).unwrap();
    let deadline = receiver.deadline().unwrap();
    clock.advance(Duration::from_millis(99)).unwrap();
    ingest(&mut receiver, clock.now(), frame(0, 2), gap).unwrap();
    assert_eq!(receiver.deadline(), Some(deadline));
    assert!(
        receiver
            .block_ack_request(clock.now(), SequenceNumber::new(4094).unwrap(), gap, |_| {})
            .unwrap()
            .is_none()
    );
    assert_eq!(
        receiver.deadline(),
        Some(deadline),
        "a stale BAR cannot postpone the hole"
    );
    assert_eq!(receiver.expire_gap(clock.now(), gap, |_| {}), Ok(None));
    clock.advance_to(deadline);
    let release = listed(|out| receiver.expire_gap(clock.now(), gap, out).unwrap().unwrap());
    assert_eq!(release.1, [1, 2]);
    assert_eq!(receiver.deadline(), None);
}

/// Two holes: a frame that comes late closes the first, and the second has its whole time from
/// then, whether the late frame let others go or was alone.
#[test]
fn a_second_hole_has_its_own_time_once_a_frame_closed_the_first() {
    let gap = Duration::from_millis(100);
    // 4094 is missing, and behind it 0 (4095 waits) or 4095 itself.
    for held in [&[(4095, 1), (1, 3)][..], &[(0, 2)][..]] {
        let clock = VirtualClock::new();
        let mut receiver = session(&clock, 0);
        for (sequence, slot) in held {
            ingest(&mut receiver, clock.now(), frame(*sequence, *slot), gap).unwrap();
        }
        let first = receiver.deadline().unwrap();
        clock.advance(Duration::from_millis(90)).unwrap();
        let late = frame(4094, 0);
        if receiver.pass(clock.now(), late.sequence, gap) == Ok(Passage::Admission) {
            ingest(&mut receiver, clock.now(), late, gap).unwrap();
        }
        let second = clock.now().checked_add(gap).unwrap();
        assert_eq!(receiver.deadline(), Some(second));
        clock.advance_to(first);
        assert_eq!(receiver.expire_gap(clock.now(), gap, |_| {}), Ok(None));
        clock.advance_to(second);
        assert!(
            receiver
                .expire_gap(clock.now(), gap, |_| {})
                .unwrap()
                .is_some()
        );
        assert_eq!(receiver.deadline(), None);
    }
}

#[test]
fn inactivity_refreshes_on_rx_and_expiry_releases_the_bank_and_frames() {
    let clock = VirtualClock::new();
    let mut receiver = session(&clock, 20);
    let gap = Duration::from_millis(100);
    let initial = receiver.deadline().unwrap();
    clock.advance(Duration::from_millis(10)).unwrap();
    receiver.heard(clock.now());
    ingest(&mut receiver, clock.now(), frame(4095, 2), gap).unwrap();
    clock.advance_to(initial);
    assert!(!receiver.expired(clock.now()));
    clock.advance_to(receiver.deadline().unwrap());
    assert!(receiver.expired(clock.now()));
    let release = listed(|out| receiver.stop(out));
    assert_eq!(release.1, [2]);
}

#[test]
fn overflowing_deadline_refuses_negotiation_without_creating_a_session() {
    let clock = VirtualClock::starting_at(Instant::from_micros(u64::MAX));
    let response = RxBlockAckNegotiation::<8>::request(
        request(
            0,
            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckTimeout::of(
                oer_protocols_ieee80211_wire::tsf::TimeUnits::new(1),
            ),
        ),
        AmsduInAmpdu::Delivered,
        clock.now(),
    )
    .err()
    .unwrap();
    assert_eq!(response.status, AddbaStatus::RequestDeclined);
}

#[test]
fn invalid_timer_inputs_leave_the_reorder_owner_unchanged() {
    let clock = VirtualClock::new();
    let mut receiver = session(&clock, 0);
    assert_eq!(
        ingest(&mut receiver, clock.now(), frame(4095, 1), Duration::ZERO),
        Err(RxBlockAckError::ZeroGapTimeout)
    );
    clock.advance_to(Instant::from_micros(u64::MAX));
    assert_eq!(
        ingest(
            &mut receiver,
            clock.now(),
            frame(4095, 1),
            Duration::from_micros(1)
        ),
        Err(RxBlockAckError::DeadlineOverflow)
    );
    let release = listed(|out| receiver.stop(out));
    assert!(release.1.is_empty());
}
