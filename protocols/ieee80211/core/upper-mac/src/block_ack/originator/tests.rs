use core::num::NonZeroU8;

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_wire::qos::Tid;

use super::*;
use {
    crate::block_ack::{OperationalTxBlockAck, TxBlockAckResponse},
    oer_protocols_ieee80211_wire::block_ack::BlockAckAction,
};

fn originator(window: u16, amsdu_tids: &'static [WmmUserPriority]) -> TxBlockAckOriginator {
    TxBlockAckOriginator::new(TxBlockAckOriginatorConfig {
        window: oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::new(window)
            .unwrap(),
        negotiation_timeout: Duration::from_micros(100_000),
        amsdu_tids,
    })
    .unwrap()
}

fn response(dialog_token: u8, tid: u8, status: u16, window: u16) -> BlockAckAction {
    BlockAckAction::AddbaResponse {
        dialog_token: DialogToken::new(dialog_token),
        status: oer_protocols_ieee80211_wire::status::StatusCode::new(status),
        timeout: oer_protocols_ieee80211_wire::block_ack::frame::BlockAckTimeout::of(
            oer_protocols_ieee80211_wire::tsf::TimeUnits::new(7),
        ),
        parameters: oer_protocols_ieee80211_wire::block_ack::frame::AddbaParameters::new(
            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckPolicy::Immediate,
            oer_protocols_ieee80211_wire::block_ack::frame::AmsduSupport::Supported,
            Tid::new(tid).unwrap(),
            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::new(window).map_or(
                oer_protocols_ieee80211_wire::block_ack::frame::BufferSize::Unnamed,
                oer_protocols_ieee80211_wire::block_ack::frame::BufferSize::Window,
            ),
        ),
    }
}

#[test]
fn the_tids_share_one_token_sequence_and_route_responses() {
    let mut originator = originator(32, &[WmmUserPriority::UP0]);
    let at = Instant::from_micros(0);
    let tid0 = originator.begin(WmmUserPriority::UP0, at).unwrap();
    let tid7 = originator.begin(WmmUserPriority::UP7, at).unwrap();
    let tid5 = originator.begin(WmmUserPriority::UP5, at).unwrap();
    assert_eq!(
        [
            tid0.ask.dialog_token,
            tid7.ask.dialog_token,
            tid5.ask.dialog_token
        ],
        [1, 2, 3].map(DialogToken::new)
    );
    assert_eq!(originator.alarm(WmmUserPriority::UP7), Some(tid7.alarm));
    assert_eq!(
        originator.on_response_action(response(tid7.ask.dialog_token.value(), 7, 0, 16)),
        TxBlockAckResponseDisposition::Matched(TxBlockAckOriginatorResponse {
            tid: WmmUserPriority::UP7,
            response: TxBlockAckResponse::Operational(OperationalTxBlockAck {
                tid: WmmUserPriority::UP7,
                window: oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<
                    16,
                >(),
                timeout: oer_protocols_ieee80211_wire::block_ack::frame::BlockAckTimeout::of(
                    oer_protocols_ieee80211_wire::tsf::TimeUnits::new(7)
                ),
                amsdu: AmsduSupport::NotSupported,
            }),
        })
    );
    assert_eq!(originator.alarm(WmmUserPriority::UP7), None);
    // TID 0 may carry A-MSDUs, as the configuration allows.
    assert!(matches!(
        originator.on_response_action(response(tid0.ask.dialog_token.value(), 0, 0, 16)),
        TxBlockAckResponseDisposition::Matched(TxBlockAckOriginatorResponse {
            response: TxBlockAckResponse::Operational(OperationalTxBlockAck {
                amsdu: AmsduSupport::Supported,
                ..
            }),
            ..
        })
    ));
    assert_eq!(
        originator.expire_next(Instant::from_micros(100_000)),
        Some(WmmUserPriority::UP5)
    );
    assert_eq!(originator.expire_next(Instant::from_micros(100_000)), None);
    assert!(originator.operational(WmmUserPriority::UP7).is_some());
}

#[test]
fn the_earliest_deadline_follows_the_live_negotiations() {
    let mut originator = originator(16, &[]);
    assert_eq!(originator.earliest_alarm_deadline(), None);
    originator
        .begin(WmmUserPriority::UP0, Instant::from_micros(75))
        .unwrap();
    originator
        .begin(WmmUserPriority::UP7, Instant::from_micros(25))
        .unwrap();
    originator
        .begin(WmmUserPriority::UP5, Instant::from_micros(50))
        .unwrap();
    assert_eq!(
        originator.earliest_alarm_deadline(),
        Some(Instant::from_micros(100_025))
    );
    assert_eq!(
        originator.stop(WmmUserPriority::UP7),
        TxBlockAckEnded::Negotiation
    );
    assert_eq!(
        originator.stop(WmmUserPriority::UP7),
        TxBlockAckEnded::Nothing
    );
    assert_eq!(
        originator.earliest_alarm_deadline(),
        Some(Instant::from_micros(100_050))
    );
}

#[test]
fn a_stale_token_changes_nothing() {
    let mut originator = originator(32, &[]);
    let live = originator
        .begin(WmmUserPriority::UP3, Instant::from_micros(0))
        .unwrap();
    assert_eq!(
        originator.on_response_action(response(42, 3, 0, 32)),
        TxBlockAckResponseDisposition::StaleDialogToken(DialogToken::new(42))
    );
    assert_eq!(originator.alarm(WmmUserPriority::UP3), Some(live.alarm));
}

/// The tokens go from 1 on, whichever TIDs ask, and skip zero.
#[test]
fn the_tokens_go_round_without_zero() {
    let mut originator = originator(32, &[]);
    for asked in 0..=255_u8 {
        let tid = WmmUserPriority::ALL[usize::from(asked % 8)];
        let request = originator.begin(tid, Instant::EPOCH).unwrap();
        let token = if asked == 255 { 1 } else { asked + 1 };
        assert_eq!(request.ask.dialog_token, DialogToken::new(token));
        assert_eq!(request.ask.tid, tid);
        originator.stop(tid);
    }
}

#[test]
fn attempts_requeue_until_the_peer_answers_or_they_run_out() {
    let mut originator = originator(32, &[]);
    let at = Instant::from_micros(0);
    assert!(!originator.has_pending());
    originator.queue_initial(TxBlockAckRetry {
        attempts: NonZeroU8::new(2).unwrap(),
        interval: Duration::ZERO,
    });
    for tid in WmmUserPriority::ALL {
        assert_eq!(originator.take_pending(at), Some(tid));
    }
    assert_eq!(originator.take_pending(at), None);

    // TID 0's request did not leave: its second attempt is queued.
    originator.transmit_failed(WmmUserPriority::UP0, at);
    assert_eq!(originator.take_pending(at), Some(WmmUserPriority::UP0));
    let tid0 = originator
        .begin(WmmUserPriority::UP0, Instant::from_micros(0))
        .unwrap();
    // Its second negotiation times out with no attempt left.
    assert_eq!(
        originator.expire_next(Instant::from_micros(100_000)),
        Some(WmmUserPriority::UP0)
    );
    assert!(!originator.has_pending());
    assert_ne!(tid0.ask.dialog_token, DialogToken::ZERO);

    // TID 7 is refused: the peer's answer ends its attempts.
    let tid7 = originator
        .begin(WmmUserPriority::UP7, Instant::from_micros(0))
        .unwrap();
    assert_eq!(
        originator.on_response_action(response(tid7.ask.dialog_token.value(), 7, 37, 0)),
        TxBlockAckResponseDisposition::Matched(TxBlockAckOriginatorResponse {
            tid: WmmUserPriority::UP7,
            response: TxBlockAckResponse::Rejected(
                oer_protocols_ieee80211_wire::status::StatusCode::REQUEST_DECLINED
            ),
        })
    );
    assert!(!originator.has_pending());

    // Leaving ends everything and counts what was live.
    originator
        .begin(WmmUserPriority::UP5, Instant::from_micros(0))
        .unwrap();
    assert_eq!(originator.stop_all(), 1);
    assert_eq!(originator.earliest_alarm_deadline(), None);
}

#[test]
fn a_failed_attempt_waits_the_interval_before_the_next_is_due() {
    let mut originator = originator(32, &[]);
    originator.queue_initial(TxBlockAckRetry {
        attempts: NonZeroU8::new(3).unwrap(),
        interval: Duration::from_micros(1_000_000),
    });
    let at = Instant::from_micros(500);
    assert_eq!(originator.next_pending_deadline(), Some(Instant::EPOCH));
    for tid in WmmUserPriority::ALL {
        assert_eq!(originator.take_pending(at), Some(tid));
    }
    originator.begin(WmmUserPriority::UP0, at).unwrap();
    // The response does not come: the next attempt is due one interval
    // after the timeout, not before.
    let timeout = Instant::from_micros(100_500);
    assert_eq!(originator.expire_next(timeout), Some(WmmUserPriority::UP0));
    let due = Instant::from_micros(1_100_500);
    assert_eq!(originator.next_pending_deadline(), Some(due));
    assert_eq!(
        originator.take_pending(Instant::from_micros(1_100_499)),
        None
    );
    assert_eq!(originator.take_pending(due), Some(WmmUserPriority::UP0));
    // The third and last attempt's request does not leave.
    originator.begin(WmmUserPriority::UP0, due).unwrap();
    originator.transmit_failed(WmmUserPriority::UP0, due);
    assert_eq!(
        originator.take_pending(Instant::from_micros(2_100_500)),
        Some(WmmUserPriority::UP0)
    );
    originator.transmit_failed(WmmUserPriority::UP0, Instant::from_micros(2_100_500));
    assert!(!originator.has_pending());
    assert_eq!(originator.generation(WmmUserPriority::UP3), 0);
}

fn responses(count: usize) {
    let mut seeds = std::vec::Vec::new();
    for (dialog_token, tid, status) in [(1, 0_u8, 0), (2, 7, 0), (3, 5, 37), (42, 0, 0)] {
        let parameters = (1_u16 << 1 | u16::from(tid) << 2 | 16 << 6).to_le_bytes();
        let status = u16::to_le_bytes(status);
        seeds.push([
            3,
            1,
            dialog_token,
            status[0],
            status[1],
            parameters[0],
            parameters[1],
            7,
            0,
        ]);
    }
    let seeds: std::vec::Vec<&[u8]> = seeds.iter().map(|seed| seed.as_slice()).collect();
    oer_protocols_ieee80211_wire::fuzz::inputs(&seeds, count, 32, |bytes| {
        let mut originator = originator(32, &[WmmUserPriority::UP0]);
        let at = Instant::from_micros(0);
        for tid in [0, 7, 5] {
            originator
                .begin(WmmUserPriority::new(tid).unwrap(), at)
                .unwrap();
        }
        if let Some(action) =
            oer_protocols_ieee80211_wire::block_ack::frame::parse_block_ack_action(bytes)
            && let TxBlockAckResponseDisposition::Matched(matched) =
                originator.on_response_action(action)
        {
            let _ = originator.operational(matched.tid);
        }
    });
}

#[test]
fn response_routing_never_panics() {
    responses(oer_protocols_ieee80211_wire::fuzz::QUICK);
}

#[test]
#[ignore = "the full run"]
fn response_routing_never_panics_full() {
    responses(oer_protocols_ieee80211_wire::fuzz::FULL);
}

const RETRY: TxBlockAckRetry = TxBlockAckRetry {
    attempts: NonZeroU8::new(2).unwrap(),
    interval: Duration::from_micros(1_000),
};

#[test]
fn queue_offers_one_idle_tid_and_never_a_live_one() {
    let mut originator = originator(32, &[]);
    let at = Instant::from_micros(0);
    for answer in [Ok(()), Err(TxNotQueued::Negotiating)] {
        assert_eq!(originator.queue(WmmUserPriority::UP7, RETRY), answer);
    }
    assert_eq!(originator.take_pending(at), Some(WmmUserPriority::UP7));
    assert_eq!(originator.take_pending(at), None, "only TID 7 was queued");
    let request = originator.begin(WmmUserPriority::UP7, at).unwrap();
    assert_eq!(
        originator.queue(WmmUserPriority::UP7, RETRY),
        Err(TxNotQueued::Negotiating),
        "its request is out"
    );
    originator.on_response_action(response(request.ask.dialog_token.value(), 7, 0, 32));
    let agreement = originator.operational(WmmUserPriority::UP7).unwrap();
    assert_eq!(
        originator.queue(WmmUserPriority::UP7, RETRY),
        Err(TxNotQueued::Operational)
    );
    assert_eq!(
        originator.stop(WmmUserPriority::UP7),
        TxBlockAckEnded::Agreement(agreement)
    );
    assert_eq!(
        originator.queue(WmmUserPriority::UP7, RETRY),
        Ok(()),
        "a stopped TID may negotiate again"
    );
}

/// A response that grants what cannot be used ends the negotiation it names
/// and closes that TID, and no other: no window, another TID's.
#[test]
fn an_unusable_response_ends_its_negotiation_and_closes_the_tid() {
    let tid = WmmUserPriority::UP7;
    let at = Instant::from_micros(0);
    for unusable in [
        |token| response(token, 7, 0, 0),
        |token| response(token, 5, 0, 32),
    ] {
        let mut originator = originator(32, &[]);
        let request = originator.begin(tid, at).unwrap();
        let other = WmmUserPriority::UP0;
        originator.begin(other, at).unwrap();
        let answer = originator.on_response_action(unusable(request.ask.dialog_token.value()));
        assert!(
            matches!(answer, TxBlockAckResponseDisposition::Unusable { tid: of, .. } if of == tid),
            "{answer:?}"
        );
        assert_eq!(originator.operational(tid), None);
        assert_eq!(originator.stop(tid), TxBlockAckEnded::Nothing);
        assert_eq!(originator.queue(tid, RETRY), Err(TxNotQueued::Closed));
        assert_eq!(originator.stop(other), TxBlockAckEnded::Negotiation);
    }
}

#[test]
fn a_refusal_or_spent_attempts_close_the_tid_until_stop_all() {
    let mut originator = originator(32, &[]);
    let mut at = Instant::from_micros(0);
    assert_eq!(originator.queue(WmmUserPriority::UP0, RETRY), Ok(()));
    assert_eq!(originator.take_pending(at), Some(WmmUserPriority::UP0));
    let request = originator.begin(WmmUserPriority::UP0, at).unwrap();
    originator.on_response_action(response(request.ask.dialog_token.value(), 0, 37, 32));
    assert!(originator.is_closed(WmmUserPriority::UP0));
    assert_eq!(
        originator.queue(WmmUserPriority::UP0, RETRY),
        Err(TxNotQueued::Closed)
    );

    // Two unanswered attempts close TID 5.
    assert_eq!(originator.queue(WmmUserPriority::UP5, RETRY), Ok(()));
    for _ in 0..2 {
        assert_eq!(originator.take_pending(at), Some(WmmUserPriority::UP5));
        originator.begin(WmmUserPriority::UP5, at).unwrap();
        at = at.saturating_add(Duration::from_micros(100_000));
        assert_eq!(originator.expire_next(at), Some(WmmUserPriority::UP5));
        at = at.saturating_add(Duration::from_micros(1_000));
    }
    assert!(!originator.has_pending());
    assert!(originator.is_closed(WmmUserPriority::UP5));
    assert_eq!(
        originator.queue(WmmUserPriority::UP5, RETRY),
        Err(TxNotQueued::Closed)
    );

    originator.stop_all();
    for tid in [WmmUserPriority::UP0, WmmUserPriority::UP5] {
        assert_eq!(originator.queue(tid, RETRY), Ok(()));
    }
    assert_eq!(originator.queue(WmmUserPriority::UP7, RETRY), Ok(()));
}

/// The negotiation's states as the originator answers them: open and
/// queued, its alarm not before its deadline.
#[test]
fn a_negotiation_is_queued_awaited_and_expires_only_at_its_deadline() {
    let mut originator = originator(32, &[]);
    assert!(
        !originator.is_closed(WmmUserPriority::UP7),
        "a new TID is open"
    );
    assert!(!originator.has_pending());
    assert_eq!(originator.queue(WmmUserPriority::UP7, RETRY), Ok(()));
    assert!(originator.has_pending());
    let at = Instant::from_micros(1_000);
    assert_eq!(originator.take_pending(at), Some(WmmUserPriority::UP7));
    originator.begin(WmmUserPriority::UP7, at).unwrap();
    let deadline = originator.alarm(WmmUserPriority::UP7).unwrap().deadline;
    assert_eq!(
        originator.expire_next(Instant::from_micros(deadline.as_micros() - 1)),
        None,
        "not before its deadline"
    );
    assert_eq!(originator.expire_next(deadline), Some(WmmUserPriority::UP7));
}

/// A second `queue_initial` leaves a negotiation already out alone: its
/// alarm stays, nothing for its TID is due, and the other TIDs are queued.
/// Its attempts are the new policy's, so its expiry queues a retry.
#[test]
fn queue_initial_keeps_a_negotiation_already_out() {
    let mut originator = originator(32, &[]);
    originator.queue_initial(TxBlockAckRetry {
        attempts: NonZeroU8::MIN,
        interval: RETRY.interval,
    });
    let at = Instant::from_micros(1_000);
    assert_eq!(originator.take_pending(at), Some(WmmUserPriority::UP0));
    originator.begin(WmmUserPriority::UP0, at).unwrap();
    let alarm = originator.alarm(WmmUserPriority::UP0).unwrap();
    originator.queue_initial(RETRY);
    assert_eq!(
        originator.alarm(WmmUserPriority::UP0),
        Some(alarm),
        "its alarm stays"
    );
    let [_, others @ ..] = WmmUserPriority::ALL;
    for tid in others {
        assert_eq!(originator.take_pending(at), Some(tid));
    }
    assert_eq!(originator.take_pending(at), None, "nothing due for TID 0");
    assert_eq!(
        originator.expire_next(alarm.deadline),
        Some(WmmUserPriority::UP0)
    );
    assert!(
        !originator.is_closed(WmmUserPriority::UP0),
        "the new attempts remain"
    );
    assert_eq!(
        originator.next_pending_deadline(),
        Some(alarm.deadline.saturating_add(RETRY.interval))
    );
}
