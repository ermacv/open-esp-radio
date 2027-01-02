use super::super::test_support::{BSSID, LOCAL, association_response, deauthentication};
use super::*;
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::station::StaDisconnectKind;

const POLICY: StaAssociationPolicy = crate::policy::tests::VALUES.association;

fn at(millis: u64) -> Instant {
    Instant::from_micros(millis * 1_000)
}

fn ms(millis: u64) -> Duration {
    Duration::from_micros(millis * 1_000)
}

fn begin() -> StaAssociationRuntime {
    StaAssociationRuntime::new(
        OwnAddress::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(LOCAL)).unwrap(),
        ),
        Bssid::new(oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID)).unwrap())
            .unwrap(),
        LinkProtection::Ccmp,
        &POLICY,
    )
}

const ANSWER: Duration = POLICY.answer.get();

/// The request that is owed goes at `now`.
fn goes(runtime: &mut StaAssociationRuntime, now: Instant) {
    assert!(runtime.owes_request(now), "the request is due");
    runtime.request_goes(now);
    assert!(runtime.request_out() && !runtime.owes_request(now));
}

fn continuing(event: StaAssociationEvent) {
    assert!(
        matches!(event, StaAssociationEvent::Going),
        "the association continues: {event:?}"
    );
}

/// One whose first request went at zero, and was heard.
fn begun() -> StaAssociationRuntime {
    let mut runtime = begin();
    goes(&mut runtime, at(0));
    runtime.request_heard(at(0), ANSWER);
    runtime
}

fn failed(event: StaAssociationEvent, expected: StaAssociationFailure) {
    let StaAssociationEvent::Failed { failure } = event else {
        panic!("expected a failure terminal: {event:?}");
    };
    assert_eq!(failure, expected);
}

/// The time of an answer is that of the acknowledgement and not of the request. Before it nothing goes again; then the next
/// request does, until none is left.
#[test]
fn a_request_that_was_heard_is_not_repeated_before_its_answers_time() {
    let mut runtime = begin();
    let mut now = at(0);
    for left in (0..POLICY.requests.get()).rev() {
        goes(&mut runtime, now);
        assert_eq!(runtime.next_deadline(), None, "the frame has its own end");
        now = now.saturating_add(ms(30));
        runtime.request_heard(now, ANSWER);
        let end = now.saturating_add(ANSWER);
        assert_eq!(runtime.next_deadline(), Some(end));
        for millis in [1, 200, 250, 999] {
            let before = now.saturating_add(ms(millis));
            assert_eq!(runtime.on_deadline(before), Ok(()));
            assert!(!runtime.owes_request(before), "{millis} ms behind it");
        }
        now = end;
        let ended = runtime.on_deadline(now);
        match left {
            0 => assert_eq!(ended, Err(StaAssociationFailure::Timeout)),
            _ => assert_eq!(ended, Ok(())),
        }
    }
}

#[test]
fn a_request_that_nobody_heard_goes_again_at_once() {
    let mut runtime = begin();
    for _ in 1..POLICY.requests.get() {
        goes(&mut runtime, at(5));
        assert_eq!(runtime.request_unheard(), Ok(()));
    }
    goes(&mut runtime, at(5));
    assert_eq!(
        runtime.request_unheard(),
        Err(StaAssociationFailure::Timeout)
    );
}

/// A time that came is asked for once: the next request may have to wait for the last one's end, and no time wakes the
/// station again and again meanwhile.
#[test]
fn the_end_of_a_comebacks_wait_is_no_deadline_any_more() {
    let mut runtime = begun();
    continuing(runtime.observe_management_frame(&refused_temporarily(1), at(1), &POLICY));
    let back = runtime.next_deadline().unwrap();
    assert_eq!(runtime.on_deadline(at(2)), Ok(()));
    assert_eq!(runtime.next_deadline(), Some(back), "it is not there yet");
    assert_eq!(runtime.on_deadline(back), Ok(()));
    assert_eq!(runtime.next_deadline(), None);
    goes(&mut runtime, back);
}

/// The end of a request that the access point answered already is told in the wait that the answer began.
#[test]
fn the_end_of_a_request_that_is_not_out_changes_nothing() {
    for heard in [true, false] {
        let mut runtime = begin();
        goes(&mut runtime, at(0));
        continuing(runtime.observe_management_frame(&refused_temporarily(1_000), at(1), &POLICY));
        let back = runtime.next_deadline();
        if heard {
            runtime.request_heard(at(2), ANSWER);
        } else {
            assert_eq!(runtime.request_unheard(), Ok(()));
        }
        assert_eq!(runtime.next_deadline(), back);
        assert!(!runtime.owes_request(at(2)));
        // Nor is it one of those behind the refusal.
        let now = back.unwrap();
        for _ in 1..POLICY.requests.get() {
            goes(&mut runtime, now);
            assert_eq!(runtime.request_unheard(), Ok(()));
        }
        assert!(runtime.owes_request(now));
    }
}

/// An answer that comes before its request's end, or behind one that is told as unheard, is the answer.
#[test]
fn an_answer_is_taken_wherever_its_request_stands() {
    for unheard in [false, true] {
        let mut runtime = begin();
        goes(&mut runtime, at(0));
        if unheard {
            assert_eq!(runtime.request_unheard(), Ok(()));
        }
        let event = runtime.observe_management_frame(&association_response(0), at(1), &POLICY);
        assert!(matches!(event, StaAssociationEvent::Associated { .. }));
    }
}

#[test]
fn association_runtime_accepts_only_selected_peer_response() {
    let mut runtime = begun();
    let mut other_peer = association_response(0);
    other_peer[10] ^= 1;
    continuing(runtime.observe_management_frame(&other_peer, at(1), &POLICY));
    let event = runtime.observe_management_frame(&association_response(0), at(1), &POLICY);
    let StaAssociationEvent::Associated { response } = event else {
        panic!("selected peer succeeds: {event:?}");
    };
    assert_eq!(
        response,
        AssociationResponse {
            capability_info:
                oer_protocols_ieee80211_wire::management::CapabilityInformation::from_bytes([
                    0x31, 0x04
                ]),
            status_code: oer_protocols_ieee80211_wire::status::StatusCode::SUCCESS,
            association_id: oer_protocols_ieee80211_wire::management::AidField::from_bytes([
                42, 0xc0
            ]),
            ht_peer: None,
            ht_operation: oer_protocols_ieee80211_wire::station_beacon::HtOperationSaid::Nothing,
            class: oer_protocols_ieee80211_wire::channel_switch::OperatingClassSaid::Nothing,
            he: oer_protocols_ieee80211_wire::station::ResponseHeElements::NONE,
            wmm_element: oer_protocols_ieee80211_wire::scan::ElementPresence::Absent,
            wmm_parameters: None,
            association_comeback: None,
            max_idle: None,
        }
    );
}

#[test]
fn association_runtime_reports_peer_disconnect_and_rejection() {
    let mut disconnected = begun();
    failed(
        disconnected.observe_management_frame(&deauthentication(7), at(0), &POLICY),
        StaAssociationFailure::PeerDisconnect(StaDisconnect {
            kind: StaDisconnectKind::Deauthentication,
            reason_code: oer_protocols_ieee80211_wire::status::ReasonCode::INVALID_CLASS3_FRAME,
        }),
    );
    let mut rejected = begun();
    failed(
        rejected.observe_management_frame(&association_response(17), at(0), &POLICY),
        StaAssociationFailure::Rejected {
            status_code: oer_protocols_ieee80211_wire::status::StatusCode::DENIED_NO_MORE_STAS,
        },
    );
}

fn refused_temporarily(comeback_tu: u32) -> std::vec::Vec<u8> {
    let mut frame = association_response(30).to_vec();
    frame.extend_from_slice(&[56, 5, 3]);
    frame.extend_from_slice(&comeback_tu.to_le_bytes());
    frame
}

#[test]
fn a_temporary_refusal_comes_back_once_after_its_comeback_time() {
    let mut runtime = begun();
    continuing(runtime.observe_management_frame(&refused_temporarily(1_000), at(0), &POLICY));
    // (1000 + 100) TUs of 1024 us.
    let back = Instant::from_micros(1_126_400);
    assert_eq!(runtime.next_deadline(), Some(back));
    let before = at(1_126);
    assert_eq!(runtime.on_deadline(before), Ok(()));
    assert!(!runtime.owes_request(before), "comeback has not elapsed");
    goes(&mut runtime, back);
    failed(
        runtime.observe_management_frame(&refused_temporarily(1_000), at(1_127), &POLICY),
        StaAssociationFailure::ComebackRefused {
            comeback: oer_protocols_ieee80211_wire::tsf::ComebackTime::new(1_000),
        },
    );
}

#[test]
fn a_long_or_unnamed_temporary_refusal_ends_the_association() {
    let mut long = begun();
    failed(
        long.observe_management_frame(&refused_temporarily(5_001), at(0), &POLICY),
        StaAssociationFailure::ComebackRefused {
            comeback: oer_protocols_ieee80211_wire::tsf::ComebackTime::new(5_001),
        },
    );
    let mut unnamed = begun();
    failed(
        unnamed.observe_management_frame(&association_response(30), at(0), &POLICY),
        StaAssociationFailure::Rejected {
            status_code: oer_protocols_ieee80211_wire::status::StatusCode::REFUSED_TEMPORARILY,
        },
    );
}

#[test]
fn disconnect_during_comeback_ends_it() {
    let mut runtime = begun();
    continuing(runtime.observe_management_frame(&refused_temporarily(100), at(1), &POLICY));
    failed(
        runtime.observe_management_frame(&deauthentication(8), at(2), &POLICY),
        StaAssociationFailure::PeerDisconnect(StaDisconnect {
            kind: StaDisconnectKind::Deauthentication,
            reason_code: oer_protocols_ieee80211_wire::status::ReasonCode::new(8),
        }),
    );
}

/// A wait that would end past the end of time ends with it, the one behind a comeback too.
#[test]
fn a_wait_past_the_end_of_time_ends_with_it() {
    let end = Instant::from_micros(u64::MAX);
    let now = Instant::from_micros(u64::MAX - 1_000);
    let mut runtime = begin();
    goes(&mut runtime, now);
    runtime.request_heard(now, ANSWER);
    assert_eq!(runtime.next_deadline(), Some(end));
    continuing(runtime.observe_management_frame(&refused_temporarily(5_000), now, &POLICY));
    assert_eq!(runtime.next_deadline(), Some(end));
    assert!(!runtime.owes_request(now), "no request goes before");
}
