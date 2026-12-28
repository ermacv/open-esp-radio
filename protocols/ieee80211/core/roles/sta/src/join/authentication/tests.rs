use super::super::test_support::{BSSID, LOCAL, authentication_response, deauthentication};
use super::*;
use crate::policy::tests::VALUES as POLICY;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_wire::station::StaDisconnectKind;
use oer_protocols_ieee80211_wire::status::ReasonCode;

const NOW: Instant = Instant::from_micros(7);

fn takes(authentication: &mut StaOpenAuthentication, frame: &[u8]) -> StaAuthenticationEvent {
    authentication.observe_management_frame(
        frame,
        OwnAddress::new(IndividualAddress::new(Eui48::new(LOCAL)).unwrap()),
        Bssid::new(IndividualAddress::new(Eui48::new(BSSID)).unwrap()).unwrap(),
    )
}

/// One whose first request is out.
fn begun() -> StaOpenAuthentication {
    let mut authentication = StaOpenAuthentication::new(POLICY.authentications);
    assert!(authentication.owes_request());
    authentication.request_goes();
    authentication
}

/// Each way an attempt ends without an answer: nobody heard it, or nobody answered in time.
#[test]
fn the_requests_stop_at_the_limit() {
    for heard in [false, true] {
        let mut authentication = begun();
        for left in (0..POLICY.authentications.get()).rev() {
            let ends = if heard {
                assert_eq!(
                    authentication.request_heard(NOW, POLICY.authentication.get()),
                    StaAuthenticationEvent::Going
                );
                let until = NOW.saturating_add(POLICY.authentication.get());
                assert_eq!(authentication.next_deadline(), Some(until));
                let before = until.checked_sub(Duration::from_micros(1)).unwrap();
                assert_eq!(
                    authentication.on_deadline(before),
                    StaAuthenticationEvent::Going
                );
                assert!(!authentication.owes_request());
                authentication.on_deadline(until)
            } else {
                authentication.request_unheard()
            };
            if left == 0 {
                let failure = StaAuthenticationFailure::Timeout;
                assert_eq!(ends, StaAuthenticationEvent::Failed(failure));
            } else {
                assert_eq!(ends, StaAuthenticationEvent::Going);
                assert!(authentication.owes_request());
                authentication.request_goes();
            }
        }
        assert!(!authentication.owes_request());
        assert_eq!(authentication.next_deadline(), None);
    }
}

#[test]
fn another_frame_changes_nothing_and_the_answer_ends_it() {
    let mut authentication = begun();
    assert_eq!(
        takes(&mut authentication, &[0; 30]),
        StaAuthenticationEvent::Going
    );
    assert!(authentication.request_out());
    let answer = authentication_response(0);
    assert_eq!(
        takes(&mut authentication, &answer),
        StaAuthenticationEvent::Authenticated
    );
    // It is over: the end of its request, a second answer and time say nothing.
    let _ = authentication.request_heard(NOW, POLICY.authentication.get());
    assert_eq!(
        takes(&mut authentication, &answer),
        StaAuthenticationEvent::Going
    );
    assert_eq!(authentication.next_deadline(), None);
}

/// A disconnection asks for the next request, whose turn the end of the last one does not take. A
/// refusal ends it.
#[test]
fn a_disconnection_is_tried_again_and_a_refusal_is_not() {
    let mut authentication = begun();
    assert_eq!(
        takes(&mut authentication, &deauthentication(1)),
        StaAuthenticationEvent::Going
    );
    for _ in 0..2 {
        assert!(authentication.owes_request());
        assert_eq!(
            authentication.request_unheard(),
            StaAuthenticationEvent::Going
        );
        assert_eq!(
            takes(&mut authentication, &authentication_response(0)),
            StaAuthenticationEvent::Going
        );
    }
    authentication.request_goes();
    assert_eq!(
        takes(&mut authentication, &authentication_response(17)),
        StaAuthenticationEvent::Failed(StaAuthenticationFailure::Rejected {
            status_code: StatusCode::DENIED_NO_MORE_STAS
        })
    );
    let mut last = begun();
    last.left = 0;
    assert_eq!(
        takes(&mut last, &deauthentication(1)),
        StaAuthenticationEvent::Failed(StaAuthenticationFailure::PeerDisconnect(StaDisconnect {
            kind: StaDisconnectKind::Deauthentication,
            reason_code: ReasonCode::UNSPECIFIED
        }))
    );
}
