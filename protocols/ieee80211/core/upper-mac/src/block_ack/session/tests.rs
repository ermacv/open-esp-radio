use super::*;
use crate::seq;

const VALUES: TxBlockAckPolicyValues = TxBlockAckPolicyValues {
    window: oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<32>(),
    negotiation_timeout: Duration::from_micros(100_000),
    retry: TxBlockAckRetry {
        attempts: NonZeroU8::MIN,
        interval: Duration::ZERO,
    },
    amsdu_tids: &[TID],
};
const POLICY: TxBlockAckPolicy = match TxBlockAckPolicy::new(VALUES) {
    Ok(policy) => policy,
    Err(_) => panic!("the values are a policy"),
};
const TID: WmmUserPriority = WmmUserPriority::UP7;

fn at(micros: u64) -> Instant {
    Instant::from_micros(micros)
}

#[test]
fn request_encoding_is_exact_and_bounded() {
    let mut session = TxBlockAckSession::new(TID);
    let request = session.begin(&POLICY, at(50)).unwrap();
    assert_eq!(request.ask.dialog_token.value(), 1);
    assert_eq!(request.alarm.deadline, at(100_050));
    assert_eq!(
        request.ask.body(seq(0x0abc)),
        [3, 0, 1, 0x1f, 0x08, 0, 0, 0xc0, 0xab]
    );
}

#[test]
fn a_deadline_past_the_time_range_refuses_the_negotiation() {
    let mut session = TxBlockAckSession::new(TID);
    assert_eq!(
        session.begin(&POLICY, at(u64::MAX - 1)),
        Err(TxBlockAckError::DeadlineOverflow)
    );
    assert!(!session.is_awaiting());
}

#[test]
fn a_zero_negotiation_timeout_is_refused() {
    let values = TxBlockAckPolicyValues {
        negotiation_timeout: Duration::ZERO,
        ..VALUES
    };
    let refused = Err(TxBlockAckError::ZeroTimeout);
    assert_eq!(TxBlockAckPolicy::new(values), refused);
}

#[test]
fn matching_response_commits_only_the_static_window() {
    let mut session = TxBlockAckSession::new(TID);
    let request = session.begin(&POLICY, at(0)).unwrap();
    let response = [
        3,
        1,
        request.ask.dialog_token.value(),
        0,
        0,
        0x1f,
        0x08,
        0,
        0,
    ];
    let agreement = OperationalTxBlockAck {
        tid: WmmUserPriority::UP7,
        window: oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<32>(),
        timeout: oer_protocols_ieee80211_wire::block_ack::frame::BlockAckTimeout::NEVER,
        amsdu: AmsduSupport::Supported,
    };
    assert_eq!(
        session.on_response(&POLICY, &response),
        Ok(TxBlockAckResponse::Operational(agreement))
    );
    assert_eq!(session.operational(), Some(agreement));
    assert_eq!(session.on_alarm(request.alarm), TxBlockAckAlarmed::Stale);
}

#[test]
fn matching_response_accepts_an_addba_extension_ie() {
    let mut session = TxBlockAckSession::new(TID);
    let request = session.begin(&POLICY, at(0)).unwrap();
    let response = [
        3,
        1,
        request.ask.dialog_token.value(),
        0,
        0,
        0x1f,
        0x08,
        0,
        0,
        159,
        1,
        0,
    ];
    assert!(matches!(
        session.on_response(&POLICY, &response),
        Ok(TxBlockAckResponse::Operational(_))
    ));
}

#[test]
fn stale_alarm_cannot_cancel_a_new_generation() {
    let mut session = TxBlockAckSession::new(TID);
    let stale = session.begin(&POLICY, at(0)).unwrap().alarm;
    let current = session.begin(&POLICY, at(10)).unwrap().alarm;
    assert_eq!(session.on_alarm(stale), TxBlockAckAlarmed::Stale);
    assert_eq!(session.on_alarm(current), TxBlockAckAlarmed::Cancelled);
    assert_eq!(session.operational(), None);
}

/// A response with a larger window than was asked for is an acceptance, and ours is the smaller of
/// the two (IEEE Std 802.11-2024, 10.25.2). One that names none is not.
#[test]
fn a_larger_window_is_an_acceptance_of_ours() {
    let answer = |window: u16| {
        let mut session = TxBlockAckSession::new(TID);
        let request = session.begin(&POLICY, at(0)).unwrap();
        let parameters = encode_ba_parameters(7, window, AmsduSupport::NotSupported).to_le_bytes();
        let token = request.ask.dialog_token.value();
        session.on_response(
            &POLICY,
            &[3, 1, token, 0, 0, parameters[0], parameters[1], 0, 0],
        )
    };
    let Ok(TxBlockAckResponse::Operational(agreement)) = answer(64) else {
        panic!("it is an acceptance");
    };
    assert_eq!(agreement.window, VALUES.window);
    let Ok(TxBlockAckResponse::Operational(agreement)) = answer(2) else {
        panic!("it is an acceptance");
    };
    assert_eq!(agreement.window.get(), 2);
    assert_eq!(answer(0), Err(TxBlockAckError::NoWindow));
}

#[test]
fn a_window_wider_than_a_blockacks_bitmap_is_refused() {
    assert_eq!(
        TxBlockAckPolicy::new(TxBlockAckPolicyValues {
            window: oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<65>(
            ),
            ..VALUES
        }),
        Err(TxBlockAckError::InvalidWindow(
            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<65>()
        ))
    );
}

#[test]
fn rejected_response_returns_to_idle_without_a_timer_retry() {
    let mut session = TxBlockAckSession::new(TID);
    let request = session.begin(&POLICY, at(0)).unwrap();
    let response = [3, 1, request.ask.dialog_token.value(), 37, 0, 0, 0, 0, 0];
    assert_eq!(
        session.on_response(&POLICY, &response),
        Ok(TxBlockAckResponse::Rejected(
            oer_protocols_ieee80211_wire::status::StatusCode::REQUEST_DECLINED
        ))
    );
    assert_eq!(session.operational(), None);
    assert_eq!(session.on_alarm(request.alarm), TxBlockAckAlarmed::Stale);
}

fn responses(count: usize) {
    let parameters = encode_ba_parameters(7, 32, AmsduSupport::Supported).to_le_bytes();
    let accepted = [3, 1, 1, 0, 0, parameters[0], parameters[1], 0, 0];
    let mut extended = std::vec::Vec::from(accepted);
    // An HE peer's ADDBA Extension element after the fixed fields.
    extended.extend_from_slice(&[159, 1, 0]);
    let rejected = [3, 1, 1, 37, 0, 0, 0, 0, 0];
    oer_protocols_ieee80211_wire::fuzz::inputs(
        &[&accepted, &extended, &rejected],
        count,
        32,
        |bytes| {
            let mut session = TxBlockAckSession::new(TID);
            let request = session.begin(&POLICY, at(0)).unwrap();
            assert_eq!(request.ask.dialog_token, DialogToken::new(1));
            if let Ok(TxBlockAckResponse::Operational(agreement)) =
                session.on_response(&POLICY, bytes)
            {
                assert!(agreement.window <= VALUES.window);
                assert_eq!(session.operational(), Some(agreement));
            }
        },
    );
}

#[test]
fn response_handling_never_panics() {
    responses(oer_protocols_ieee80211_wire::fuzz::QUICK);
}

#[test]
#[ignore = "the full run"]
fn response_handling_never_panics_full() {
    responses(oer_protocols_ieee80211_wire::fuzz::FULL);
}

// Fixture encoding for independently constructed peer responses.
const fn encode_ba_parameters(tid: u8, window: u16, amsdu: AmsduSupport) -> u16 {
    (matches!(amsdu, AmsduSupport::Supported) as u16) | 1 << 1 | (tid as u16) << 2 | window << 6
}
