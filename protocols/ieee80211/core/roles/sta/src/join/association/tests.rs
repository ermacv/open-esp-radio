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

fn begin(now: Instant) -> Result<StaAssociationRuntime, StaAssociationFailure> {
    StaAssociationRuntime::new(
        OwnAddress::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(LOCAL)).unwrap(),
        ),
        Bssid::new(oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID)).unwrap())
            .unwrap(),
        LinkProtection::Ccmp,
        now,
        &POLICY,
    )
}

fn transmit(runtime: &mut StaAssociationRuntime, now: Instant) -> StaAssociationAttempt {
    let StaAssociationPoll::Transmit(attempt) = runtime.poll(now, &POLICY) else {
        panic!("the request is due");
    };
    attempt
}

fn continuing(event: StaAssociationEvent) {
    assert!(
        matches!(event, StaAssociationEvent::Going),
        "the association continues: {event:?}"
    );
}

/// One whose first request went at zero.
fn begun() -> StaAssociationRuntime {
    let mut runtime = begin(at(0)).unwrap();
    assert_eq!(transmit(&mut runtime, at(0)).ordinal, 1);
    runtime
}

fn failed(event: StaAssociationEvent, expected: StaAssociationFailure) {
    let StaAssociationEvent::Failed { failure } = event else {
        panic!("expected a failure terminal: {event:?}");
    };
    assert_eq!(failure, expected);
}

#[test]
fn association_retry_schedule_is_finite_inside_vendor_deadline() {
    for ordinal in 1..=7 {
        assert_eq!(
            POLICY.offset(ordinal),
            Some(ms(u64::from(ordinal - 1) * 160))
        );
    }
    assert_eq!(POLICY.offset(0), None);
    assert_eq!(POLICY.offset(8), None);
}

#[test]
fn association_runtime_owns_epoch_schedule_and_timeout() {
    let mut runtime = begin(at(0)).unwrap();
    let mut attempts = std::vec::Vec::new();
    let mut timed_out_at = None;

    for millis in 0..=1_000 {
        match runtime.poll(at(millis), &POLICY) {
            StaAssociationPoll::Idle => {}
            StaAssociationPoll::Transmit(attempt) => attempts.push((millis, attempt)),
            StaAssociationPoll::Failed { failure } => {
                assert_eq!(failure, StaAssociationFailure::Timeout);
                timed_out_at = Some(millis);
                break;
            }
        }
    }

    assert_eq!(timed_out_at, Some(1_000));
    assert_eq!(attempts.len(), 7);
    for (index, (millis, attempt)) in attempts.into_iter().enumerate() {
        assert_eq!(millis, index as u64 * 160);
        assert_eq!(attempt.ordinal, index as u16 + 1);
        assert_eq!(attempt.offset, ms(index as u64 * 160));
    }
    // Asked again it says the same.
    assert_eq!(
        runtime.poll(at(1_001), &POLICY),
        StaAssociationPoll::Failed {
            failure: StaAssociationFailure::Timeout
        }
    );
}

#[test]
fn the_next_deadline_is_the_next_request_or_the_epoch_deadline() {
    let mut runtime = begin(at(5)).unwrap();
    assert_eq!(runtime.next_deadline(&POLICY), at(5));
    transmit(&mut runtime, at(5));
    assert_eq!(runtime.next_deadline(&POLICY), at(165));
    assert_eq!(runtime.poll(at(164), &POLICY), StaAssociationPoll::Idle);
    for request in 1..7 {
        transmit(&mut runtime, at(5 + request * 160));
    }
    assert_eq!(runtime.next_deadline(&POLICY), at(1_005));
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
    // (1000 + 100) TUs of 1024 us: 1126.4 ms, met by the first millisecond
    // poll at or after it. Poll every prior millisecond to prove no early TX.
    assert_eq!(
        runtime.next_deadline(&POLICY),
        Instant::from_micros(1_126_400)
    );
    for millis in 1..=1_126 {
        assert_eq!(
            runtime.poll(at(millis), &POLICY),
            StaAssociationPoll::Idle,
            "comeback has not elapsed"
        );
    }
    let again = transmit(&mut runtime, at(1_127));
    assert_eq!(again.ordinal, 1);
    assert_eq!(again.offset, Duration::ZERO);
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
fn association_and_comeback_require_the_complete_response_deadline() {
    let last_start = Instant::from_micros(u64::MAX - POLICY.answer.as_micros());
    let runtime = begin(last_start).unwrap();
    assert_eq!(runtime.response_deadline(), Instant::from_micros(u64::MAX));
    assert!(matches!(
        begin(last_start.checked_add(Duration::from_micros(1)).unwrap()),
        Err(StaAssociationFailure::DeadlineOverflow)
    ));
    // One case cannot fit the comeback itself; another fits the comeback,
    // but cannot fit its new response epoch. Both end explicitly.
    for now in [last_start, Instant::from_micros(u64::MAX - 6_000_000)] {
        let mut runtime = begin(now).unwrap();
        failed(
            runtime.observe_management_frame(&refused_temporarily(5_000), now, &POLICY),
            StaAssociationFailure::DeadlineOverflow,
        );
    }
}

#[test]
fn disconnect_during_comeback_ends_it() {
    let mut runtime = begin(at(0)).unwrap();
    continuing(runtime.observe_management_frame(&refused_temporarily(100), at(1), &POLICY));
    failed(
        runtime.observe_management_frame(&deauthentication(8), at(2), &POLICY),
        StaAssociationFailure::PeerDisconnect(StaDisconnect {
            kind: StaDisconnectKind::Deauthentication,
            reason_code: oer_protocols_ieee80211_wire::status::ReasonCode::new(8),
        }),
    );
}
