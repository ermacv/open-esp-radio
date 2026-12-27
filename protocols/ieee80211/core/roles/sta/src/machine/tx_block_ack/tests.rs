use super::*;
use oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow;
use oer_protocols_ieee80211_wire::management::DialogToken;
use oer_protocols_ieee80211_wire::qos::Tid;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;

const VALUES: StaTxBlockAckPolicyValues = StaTxBlockAckPolicyValues {
    window: oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<32>(),
    negotiation_timeout: Duration::from_millis(100),
    retry: TxBlockAckRetry {
        attempts: core::num::NonZeroU8::new(2).unwrap(),
        interval: Duration::from_millis(10),
    },
    inactivity: Duration::from_secs(5),
    retry_members: oer_protocols_ieee80211_core_datapath::AggregateRetry { attempts: 4 },
};

/// The policy of the tests, which a const item checks.
pub(crate) const POLICY: StaTxBlockAckPolicy = match StaTxBlockAckPolicy::new(VALUES) {
    Ok(policy) => policy,
    Err(_) => panic!("the values are a policy"),
};

fn at(millis: u64) -> Instant {
    Instant::from_micros(millis * 1_000)
}

fn response(dialog_token: u8, tid: u8, status: u16, window: u16) -> BlockAckAction {
    BlockAckAction::AddbaResponse {
        dialog_token: DialogToken::new(dialog_token),
        status: oer_protocols_ieee80211_wire::status::StatusCode::new(status),
        timeout: oer_protocols_ieee80211_wire::block_ack::frame::BlockAckTimeout::NEVER,
        parameters: oer_protocols_ieee80211_wire::block_ack::frame::AddbaParameters::new(
            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckPolicy::Immediate,
            oer_protocols_ieee80211_wire::block_ack::frame::AmsduSupport::NotSupported,
            Tid::new(tid).unwrap(),
            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::new(window).map_or(
                oer_protocols_ieee80211_wire::block_ack::frame::BufferSize::Unnamed,
                oer_protocols_ieee80211_wire::block_ack::frame::BufferSize::Window,
            ),
        ),
    }
}

/// An admitted association with data of `tid` and no agreement yet.
pub(crate) fn negotiating(tid: WmmUserPriority) -> StaTxBlockAck {
    let mut tx = StaTxBlockAck::new(&POLICY);
    tx.associate(BlockAckAdmission::Admitted);
    tx.traffic(tid);
    tx
}

/// A refused TID above the first owes a DELBA of itself alone.
#[test]
fn a_refused_response_owes_the_delba_of_its_own_tid() {
    let mut tx = negotiating(WmmUserPriority::UP5);
    tx.poll(at(0), SendRoom::Free);
    let request = tx.begin(WmmUserPriority::UP5, at(0)).unwrap();
    assert!(tx.on_action(response(request.ask.dialog_token.value(), 5, 0, 0), at(1)));
    assert_eq!(
        tx.poll(at(1), SendRoom::Free),
        Some(TxBlockAckOwed::Delba {
            tid: WmmUserPriority::UP5
        })
    );
    tx.delba_sent(WmmUserPriority::UP0);
    assert!(tx.may_owe(at(1)), "another TID's DELBA went");
    tx.delba_sent(WmmUserPriority::UP5);
    assert_eq!(tx.poll(at(1), SendRoom::Free), None);
}

/// An admitted association whose TID 0 agreement is operational.
pub(crate) fn operational() -> StaTxBlockAck {
    let mut tx = StaTxBlockAck::new(&POLICY);
    tx.associate(BlockAckAdmission::Admitted);
    tx.traffic(WmmUserPriority::UP0);
    assert_eq!(
        tx.poll(at(0), SendRoom::Free),
        Some(TxBlockAckOwed::Negotiate {
            tid: WmmUserPriority::UP0
        })
    );
    let request = tx.begin(WmmUserPriority::UP0, at(0)).unwrap();
    assert!(tx.on_action(response(request.ask.dialog_token.value(), 0, 0, 32), at(1)));
    tx
}

#[test]
fn a_policy_that_cannot_negotiate_is_refused() {
    let invalid = |values| StaTxBlockAckPolicy::new(values).err();
    assert!(matches!(
        invalid(StaTxBlockAckPolicyValues {
            window: oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<65>(
            ),
            ..VALUES
        }),
        Some(StaTxBlockAckPolicyError::Agreement(_))
    ));
    assert_eq!(
        invalid(StaTxBlockAckPolicyValues {
            inactivity: Duration::ZERO,
            ..VALUES
        }),
        Some(StaTxBlockAckPolicyError::ZeroInactivity)
    );
    assert_eq!(
        invalid(StaTxBlockAckPolicyValues {
            retry_members: oer_protocols_ieee80211_core_datapath::AggregateRetry { attempts: 0 },
            ..VALUES
        }),
        Some(StaTxBlockAckPolicyError::NoMemberRetry)
    );
}

#[test]
fn data_of_a_tid_negotiates_it_only_with_an_admitting_association() {
    let mut tx = StaTxBlockAck::new(&POLICY);
    tx.associate(BlockAckAdmission::Refused);
    tx.traffic(WmmUserPriority::UP0);
    assert_eq!(
        tx.poll(at(0), SendRoom::Free),
        None,
        "a legacy or non-QoS association"
    );
    assert_eq!(tx.deadline(SendRoom::Free), None);

    tx.associate(BlockAckAdmission::Admitted);
    tx.traffic(WmmUserPriority::UP6);
    assert_eq!(
        tx.deadline(SendRoom::Blocked),
        None,
        "nothing to send takes no deadline"
    );
    assert_eq!(tx.deadline(SendRoom::Free), Some(Instant::EPOCH));
    assert_eq!(tx.poll(at(0), SendRoom::Blocked), None);
    assert_eq!(
        tx.poll(at(0), SendRoom::Free),
        Some(TxBlockAckOwed::Negotiate {
            tid: WmmUserPriority::UP6
        })
    );
    let request = tx.begin(WmmUserPriority::UP6, at(0)).unwrap();
    assert_eq!(
        (request.ask.tid, tx.stands(WmmUserPriority::UP6)),
        (WmmUserPriority::UP6, Told::Rests)
    );
    assert_eq!(
        tx.deadline(SendRoom::Free),
        Some(at(100)),
        "the response deadline"
    );
    assert!(tx.on_action(response(request.ask.dialog_token.value(), 6, 0, 16), at(3)));
    assert_eq!(
        tx.stands(WmmUserPriority::UP6),
        Told::Window(BlockAckWindow::constant::<16>())
    );
    assert_eq!(
        tx.deadline(SendRoom::Free),
        Some(at(5_003)),
        "the inactivity end"
    );
}

#[test]
fn an_unanswered_negotiation_retries_then_closes_its_tid() {
    let mut tx = StaTxBlockAck::new(&POLICY);
    tx.associate(BlockAckAdmission::Admitted);
    tx.traffic(WmmUserPriority::UP0);
    let mut now = at(0);
    for _ in 0..2 {
        assert_eq!(
            tx.poll(now, SendRoom::Free),
            Some(TxBlockAckOwed::Negotiate {
                tid: WmmUserPriority::UP0
            })
        );
        tx.begin(WmmUserPriority::UP0, now).unwrap();
        now = now.saturating_add(Duration::from_millis(100));
        assert_eq!(
            tx.poll(now, SendRoom::Free),
            None,
            "the next attempt waits its interval"
        );
        now = now.saturating_add(Duration::from_millis(10));
    }
    assert_eq!(tx.poll(now, SendRoom::Free), None);
    tx.traffic(WmmUserPriority::UP0);
    assert_eq!(
        tx.poll(now, SendRoom::Free),
        None,
        "a TID whose attempts ran out stays closed"
    );
    tx.associate(BlockAckAdmission::Admitted);
    tx.traffic(WmmUserPriority::UP0);
    assert_eq!(
        tx.poll(now, SendRoom::Free),
        Some(TxBlockAckOwed::Negotiate {
            tid: WmmUserPriority::UP0
        }),
        "a new association offers it again"
    );
}

#[test]
fn a_request_that_did_not_leave_retries_after_the_interval() {
    let mut tx = StaTxBlockAck::new(&POLICY);
    tx.associate(BlockAckAdmission::Admitted);
    tx.traffic(WmmUserPriority::UP1);
    assert_eq!(
        tx.poll(at(0), SendRoom::Free),
        Some(TxBlockAckOwed::Negotiate {
            tid: WmmUserPriority::UP1
        })
    );
    tx.begin(WmmUserPriority::UP1, at(0)).unwrap();
    tx.request_failed(WmmUserPriority::UP1, at(2));
    assert_eq!(tx.deadline(SendRoom::Free), Some(at(12)));
    assert_eq!(tx.poll(at(11), SendRoom::Free), None);
    assert_eq!(
        tx.poll(at(12), SendRoom::Free),
        Some(TxBlockAckOwed::Negotiate {
            tid: WmmUserPriority::UP1
        })
    );
}

#[test]
fn only_due_work_makes_the_agreements_owe() {
    let mut tx = StaTxBlockAck::new(&POLICY);
    tx.associate(BlockAckAdmission::Admitted);
    assert!(!tx.may_owe(at(0)), "a new association owes nothing");
    tx.traffic(WmmUserPriority::UP2);
    assert!(tx.may_owe(at(0)), "queued data negotiates at once");
    assert_eq!(
        tx.poll(at(0), SendRoom::Free),
        Some(TxBlockAckOwed::Negotiate {
            tid: WmmUserPriority::UP2
        })
    );
    tx.begin(WmmUserPriority::UP2, at(0)).unwrap();
    assert!(!tx.may_owe(at(99)), "the response is awaited");
    assert!(tx.may_owe(at(100)), "the response deadline is due");
    assert_eq!(tx.poll(at(100), SendRoom::Free), None);
    assert!(!tx.may_owe(at(109)), "the next attempt waits its interval");
    assert!(tx.may_owe(at(110)));
    assert_eq!(tx.deadline(SendRoom::Free), Some(at(110)));
    assert_eq!(
        tx.poll(at(110), SendRoom::Free),
        Some(TxBlockAckOwed::Negotiate {
            tid: WmmUserPriority::UP2
        })
    );
    let request = tx.begin(WmmUserPriority::UP2, at(110)).unwrap();
    assert!(tx.on_action(
        response(request.ask.dialog_token.value(), 2, 0, 32),
        at(111)
    ));
    tx.traffic(WmmUserPriority::UP2);
    assert!(
        !tx.may_owe(at(112)),
        "a live agreement with fresh data owes nothing"
    );
    assert_eq!(tx.deadline(SendRoom::Free), Some(at(5_111)));
    assert!(tx.may_owe(at(5_111)), "its inactivity end is due");
}

/// The access point's Block Ack Timeout ends an idle agreement when it is shorter than the station's
/// own policy; zero disables it, and a longer one changes nothing.
#[test]
fn an_idle_agreement_ends_by_the_shorter_of_the_two_timeouts() {
    // 1 000 TU are 1 024 ms.
    for (units, ends) in [(0, 5_001), (1_000, 1_025), (u16::MAX, 5_001)] {
        let mut tx = negotiating(WmmUserPriority::UP0);
        tx.poll(at(0), SendRoom::Free);
        let request = tx.begin(WmmUserPriority::UP0, at(0)).unwrap();
        let mut answer = response(request.ask.dialog_token.value(), 0, 0, 16);
        let BlockAckAction::AddbaResponse { timeout, .. } = &mut answer else {
            panic!("it is a response");
        };
        *timeout = oer_protocols_ieee80211_wire::block_ack::frame::BlockAckTimeout::of(
            oer_protocols_ieee80211_wire::tsf::TimeUnits::new(units),
        );
        assert!(tx.on_action(answer, at(1)));
        assert_eq!(tx.deadline(SendRoom::Free), Some(at(ends)), "{units}");
        // A BlockAck moves the end by the same span, and data alone does not.
        tx.traffic(WmmUserPriority::UP0);
        tx.answered(WmmUserPriority::UP0, at(1_000));
        assert_eq!(tx.poll(at(ends), SendRoom::Free), None);
        let delba = Some(TxBlockAckOwed::Delba {
            tid: WmmUserPriority::UP0,
        });
        assert_eq!(tx.poll(at(ends + 999), SendRoom::Free), delba);
    }
}

#[test]
fn a_refusal_closes_the_tid_without_a_delba() {
    let mut tx = StaTxBlockAck::new(&POLICY);
    tx.associate(BlockAckAdmission::Admitted);
    tx.traffic(WmmUserPriority::UP0);
    tx.poll(at(0), SendRoom::Free);
    let request = tx.begin(WmmUserPriority::UP0, at(0)).unwrap();
    assert!(tx.on_action(response(request.ask.dialog_token.value(), 0, 37, 0), at(1)));
    assert_eq!(tx.stands(WmmUserPriority::UP0), Told::Nothing);
    tx.traffic(WmmUserPriority::UP0);
    assert_eq!(tx.poll(at(2), SendRoom::Free), None);
}

/// A larger window than was asked for is an acceptance of ours (IEEE Std 802.11-2024, 10.25.2). An
/// acceptance that names none is refused with a DELBA.
#[test]
fn a_response_with_a_larger_window_is_an_acceptance() {
    for (window, accepted) in [(64, true), (0, false)] {
        let mut tx = negotiating(WmmUserPriority::UP0);
        tx.poll(at(0), SendRoom::Free);
        let request = tx.begin(WmmUserPriority::UP0, at(0)).unwrap();
        let token = request.ask.dialog_token.value();
        assert!(tx.on_action(response(token, 0, 0, window), at(1)));
        if accepted {
            assert_eq!(tx.stands(WmmUserPriority::UP0), Told::Window(VALUES.window));
            assert_eq!(tx.poll(at(1), SendRoom::Free), None);
            continue;
        }
        assert_eq!(tx.stands(WmmUserPriority::UP0), Told::Nothing);
        assert_eq!(
            tx.poll(at(1), SendRoom::Free),
            Some(TxBlockAckOwed::Delba {
                tid: WmmUserPriority::UP0
            })
        );
        tx.delba_sent(WmmUserPriority::UP0);
        tx.traffic(WmmUserPriority::UP0);
        assert_eq!(tx.poll(at(2), SendRoom::Free), None, "the TID stays closed");
    }
}

#[test]
fn an_idle_agreement_ends_with_a_delba_and_new_data_renegotiates() {
    let mut tx = operational();
    tx.answered(WmmUserPriority::UP0, at(1_000));
    tx.traffic(WmmUserPriority::UP0);
    assert_eq!(
        tx.poll(at(5_999), SendRoom::Free),
        None,
        "a BlockAck kept it active"
    );
    assert_eq!(
        tx.poll(at(6_000), SendRoom::Blocked),
        None,
        "no transmission to give"
    );
    assert_eq!(
        tx.stands(WmmUserPriority::UP0),
        Told::Nothing,
        "but the idle agreement ended"
    );
    assert_eq!(tx.deadline(SendRoom::Free), Some(Instant::EPOCH));
    assert_eq!(
        tx.poll(at(6_000), SendRoom::Free),
        Some(TxBlockAckOwed::Delba {
            tid: WmmUserPriority::UP0
        })
    );
    tx.delba_sent(WmmUserPriority::UP0);
    assert_eq!(tx.poll(at(6_000), SendRoom::Free), None);
    tx.traffic(WmmUserPriority::UP0);
    assert_eq!(
        tx.poll(at(7_000), SendRoom::Free),
        Some(TxBlockAckOwed::Negotiate {
            tid: WmmUserPriority::UP0
        })
    );
}

#[test]
fn the_recipient_s_delba_ends_the_agreement_and_receive_actions_pass_by() {
    let mut tx = operational();
    let initiator = |initiator| BlockAckAction::Delba {
        tid: Tid::constant::<0>(),
        initiator,
        reason: oer_protocols_ieee80211_wire::status::ReasonCode::new(37),
    };
    assert!(
        !tx.on_action(
            initiator(oer_protocols_ieee80211_wire::block_ack::frame::DelbaInitiator::Originator),
            at(2)
        ),
        "the AP's own agreement"
    );
    assert!(matches!(tx.stands(WmmUserPriority::UP0), Told::Window(_)));
    assert!(tx.on_action(
        initiator(oer_protocols_ieee80211_wire::block_ack::frame::DelbaInitiator::Recipient),
        at(2)
    ));
    assert_eq!(tx.stands(WmmUserPriority::UP0), Told::Nothing);
    assert_eq!(
        tx.poll(at(2), SendRoom::Free),
        None,
        "the recipient wants no answer"
    );
    let request = BlockAckAction::AddbaRequest {
        dialog_token: DialogToken::new(1),
        timeout: oer_protocols_ieee80211_wire::block_ack::frame::BlockAckTimeout::NEVER,
        starting_sequence: SequenceNumber::ZERO,
        parameters: oer_protocols_ieee80211_wire::block_ack::frame::AddbaParameters::new(
            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckPolicy::Immediate,
            oer_protocols_ieee80211_wire::block_ack::frame::AmsduSupport::NotSupported,
            Tid::constant::<0>(),
            oer_protocols_ieee80211_wire::block_ack::frame::BufferSize::Window(
                oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<64>(),
            ),
        ),
    };
    assert!(!tx.on_action(request, at(2)));
}

#[test]
fn a_stale_response_changes_nothing() {
    let mut tx = operational();
    assert!(tx.on_action(response(99, 0, 0, 32), at(2)));
    assert!(matches!(tx.stands(WmmUserPriority::UP0), Told::Window(_)));
    assert_eq!(tx.poll(at(2), SendRoom::Free), None);
}

#[test]
fn traffic_changes_the_agreements_only_when_it_queues_a_negotiation() {
    let mut tx = StaTxBlockAck::new(&POLICY);
    assert!(
        !tx.traffic(WmmUserPriority::UP0),
        "before admission it changes nothing"
    );
    tx.associate(BlockAckAdmission::Admitted);
    assert!(
        tx.traffic(WmmUserPriority::UP0),
        "an idle TID queues its negotiation"
    );
    assert!(
        !tx.traffic(WmmUserPriority::UP0),
        "a queued one is only recorded"
    );
    let mut tx = operational();
    let deadline = tx.deadline(SendRoom::Free);
    assert!(deadline.is_some());
    assert!(
        !tx.traffic(WmmUserPriority::UP0),
        "an operational one keeps its earlier inactivity end"
    );
    assert_eq!(tx.deadline(SendRoom::Free), deadline);
    assert!(!tx.may_owe(at(1_000)));
}
