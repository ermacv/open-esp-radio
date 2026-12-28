use super::*;

use MpduOutcome::{Acknowledged, Unacknowledged};
use oer_portable_values_bounded::bits::{U8, U64};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::ftm::{
    BurstsExponent, FtmErrorExponent, FtmWireError, PartialTsf, encode_measurement,
};

const PEER: u8 = 7;

/// Two attempts; an answer within 1 000, a session of 10 000.
const VALUES: FtmPolicyValues = FtmPolicyValues {
    burst_duration: Some(FtmBurstDuration::Millis8),
    min_delta: Some(delta(2)),
    ftms_per_burst: FtmsPerBurst::constant::<4>(),
    format: FtmRequestFormat::HtMixed20Mhz,
    response_timeout: NonZeroDuration::constant::<1_000>(),
    retry_interval: NonZeroDuration::constant::<100>(),
    session_timeout: NonZeroDuration::constant::<10_000>(),
    request_attempts: NonZeroU8::new(2).unwrap(),
};

const GRANTED: FtmAllocation = FtmAllocation {
    bursts: BurstsExponent::SINGLE,
    burst_duration: FtmBurstDuration::Millis8,
    min_delta: Some(delta(2)),
    first_burst: PartialTsf::from_field(10),
    asap_capable: FtmAsapCapability::Capable,
    asap: FtmAsap::AsSoonAsPossible,
    ftms_per_burst: FtmsPerBurst::constant::<4>(),
    format_and_bandwidth: FtmFormatAndBandwidth::HtMixed20Mhz,
    burst_period: BurstPeriod::NONE,
};

type Requester<'r> = FtmRequester<'r, 3>;

const fn delta(units: u8) -> MinDeltaFtm {
    MinDeltaFtm::new(NonZeroU8::new(units).unwrap())
}

fn frames(count: u8) -> FtmsPerBurst {
    FtmsPerBurst::new(U8::new(count).unwrap()).unwrap()
}

fn peer(octet: u8) -> IndividualAddress {
    IndividualAddress::new(Eui48::new([2, octet, octet, octet, octet, octet])).unwrap()
}

fn at(micros: u64) -> Instant {
    Instant::from_micros(micros)
}

fn ps<C>(picoseconds: u64) -> FtmInstant<C> {
    FtmInstant::new(U64::new(picoseconds).unwrap())
}

fn token(value: u8) -> FtmDialogToken {
    FtmDialogToken::new(NonZeroU8::new(value).unwrap())
}

/// Our times of the frame `token`: it is held for 100 ps.
fn local(token: u8) -> FtmLocalTimes {
    let arrival = 1_000 * u64::from(token);
    FtmLocalTimes {
        arrival: ps(arrival),
        ack_departure: ps(arrival + 100),
    }
}

/// The peer's times of the frame `token`: its Ack came after 400 ps.
fn follow_up(token: u8) -> FtmFollowUp {
    let departure = 5_000 * u64::from(token);
    FtmFollowUp {
        token: self::token(token),
        departure: ps(departure),
        departure_error: FtmErrorExponent::new(U8::constant::<2>()),
        time_base: FtmTimeBase::Continuous,
        ack_arrival: Some(ps(departure + 400)),
        ack_arrival_error: FtmErrorExponent::new(U8::constant::<3>()),
    }
}

fn policy(values: FtmPolicyValues) -> FtmPolicy<3> {
    FtmPolicy::new(values).unwrap()
}

/// Runs `act` on a requester of these values.
fn of(values: FtmPolicyValues, act: impl for<'r> FnOnce(Requester<'r>)) {
    let mut room = FtmRoom::EMPTY;
    act(FtmRequester::new(&mut room, policy(values)));
}

fn requester(act: impl for<'r> FnOnce(Requester<'r>)) {
    of(VALUES, act);
}

fn starts(of: &mut Requester<'_>, whom: u8, now: u64) {
    let FtmPlace::Idle(idle) = of.place() else {
        panic!("no session runs");
    };
    idle.start(peer(whom), at(now));
}

fn request<'r>(of: &mut Requester<'r>, now: u64) -> FtmTransmission<'r> {
    match of.service(at(now)) {
        FtmService::Transmit(request) => request,
        other => panic!("the request is due: {other:?}"),
    }
}

fn rests(of: &mut Requester<'_>, now: u64) -> bool {
    matches!(of.service(at(now)), FtmService::Idle)
}

/// The request to [`PEER`] was delivered at 10.
fn asked(of: &mut Requester<'_>) {
    starts(of, PEER, 10);
    let sent = request(of, 10);
    let published = of.complete(sent, Acknowledged, at(10));
    assert!(matches!(published, Some(FtmEvent::RequestPublished { .. })));
}

/// A frame of the peer at 20, over the air: its tokens, and the answer it carries.
fn hears_from(
    of: &mut Requester<'_>,
    from: u8,
    (token, follow_up): (u8, Option<FtmFollowUp>),
    response: Option<FtmResponse>,
) -> FtmHeard {
    let mut body = [0; 32];
    let element = response.map(FtmResponse::encode_element);
    let prefix = encode_measurement(NonZeroU8::new(token).map(FtmDialogToken::new), follow_up);
    let whole = prefix.iter().chain(element.iter().flatten());
    let length = whole.clone().count();
    for (to, from) in body.iter_mut().zip(whole) {
        *to = *from;
    }
    let measurement = FtmMeasurement::decode_body(&body[..length]).unwrap();
    of.on_measurement(peer(from), &measurement, local(token), at(20))
}

fn first(of: &mut Requester<'_>, token: u8, granted: FtmAllocation) -> FtmHeard {
    hears_from(of, PEER, (token, None), Some(FtmResponse::Granted(granted)))
}

/// The frame `token` with the times of the frame `follows`.
fn next(of: &mut Requester<'_>, token: u8, follows: u8) -> FtmHeard {
    hears_from(of, PEER, (token, Some(follow_up(follows))), None)
}

/// How the session with [`PEER`] ended, and the tokens of its exchanges.
fn ended(of: &mut Requester<'_>) -> (FtmEnd, std::vec::Vec<u8>) {
    let FtmPlace::Ended(ended) = of.place() else {
        panic!("the session ended");
    };
    assert_eq!(ended.peer(), peer(PEER));
    let tokens = ended.exchanges().iter();
    let tokens = tokens.map(|exchange| exchange.peer.token.value().get());
    (ended.end(), tokens.collect())
}

fn violated(of: &mut Requester<'_>) -> FtmViolation {
    match ended(of).0 {
        FtmEnd::Failed(FtmFailure::Violation(violation)) => violation,
        other => panic!("a violation: {other:?}"),
    }
}

#[test]
fn a_policy_has_room_for_its_exchanges_and_time_for_an_answer() {
    assert_eq!(FtmPolicy::<3>::new(VALUES).err(), None);
    assert_eq!(
        FtmPolicy::<2>::new(VALUES).err(),
        Some(FtmPolicyError::NoRoom { exchanges: 3 })
    );
    let equal = FtmPolicyValues {
        response_timeout: VALUES.session_timeout,
        ..VALUES
    };
    assert_eq!(FtmPolicy::<3>::new(equal).err(), None);
    let shorter = FtmPolicyValues {
        session_timeout: NonZeroDuration::constant::<999>(),
        ..VALUES
    };
    assert_eq!(
        FtmPolicy::<3>::new(shorter).err(),
        Some(FtmPolicyError::SessionShorterThanResponse)
    );
}

/// The request names what the policy prefers, a single burst and at once.
#[test]
fn a_request_asks_for_the_policys_session() {
    use oer_protocols_ieee80211_wire::ftm::FtmRequest;
    for (format, field) in [
        (FtmRequestFormat::Any, None),
        (
            FtmRequestFormat::NonHt20Mhz,
            Some(FtmFormatAndBandwidth::NonHt20Mhz),
        ),
        (
            FtmRequestFormat::HtMixed20Mhz,
            Some(FtmFormatAndBandwidth::HtMixed20Mhz),
        ),
    ] {
        of(FtmPolicyValues { format, ..VALUES }, |mut of| {
            starts(&mut of, PEER, 0);
            let sent = request(&mut of, 0);
            let read = FtmRequest::decode_body(sent.body()).unwrap();
            assert_eq!(
                read.parameters,
                Some(FtmRequestParameters {
                    bursts: Some(RequestedBursts::SINGLE),
                    burst_duration: VALUES.burst_duration,
                    min_delta: VALUES.min_delta,
                    first_burst: None,
                    asap: FtmAsap::AsSoonAsPossible,
                    ftms_per_burst: Some(VALUES.ftms_per_burst),
                    format_and_bandwidth: field,
                    burst_period: BurstPeriod::NONE,
                })
            );
        });
    }
}

/// A request goes at its time, again in the policy's time, and as often as the policy says.
#[test]
fn a_request_goes_as_often_as_the_policy_says() {
    requester(|mut of| {
        starts(&mut of, PEER, 50);
        assert_eq!(of.next_deadline(), Some(at(50)));
        assert!(rests(&mut of, 49));
        let sent = request(&mut of, 50);
        assert!(
            rests(&mut of, 90_000) && of.next_deadline().is_none(),
            "it is out"
        );
        let again = FtmEvent::RequestRetryScheduled { retry_at: at(160) };
        assert_eq!(of.complete(sent, Unacknowledged, at(60)), Some(again));
        assert!(rests(&mut of, 159));
        let sent = request(&mut of, 160);
        assert_eq!(
            of.complete(sent, Unacknowledged, at(170)),
            Some(FtmEvent::Ended)
        );
        let end = FtmEnd::Failed(FtmFailure::RequestNotDelivered);
        assert_eq!(ended(&mut of), (end, [].into()));
    });
}

/// The peer's answer is waited for until its time and no longer: then the request goes again, or was
/// the last.
#[test]
fn a_request_without_an_answer_goes_again() {
    requester(|mut of| {
        starts(&mut of, PEER, 0);
        let sent = request(&mut of, 0);
        assert_eq!(
            of.complete(sent, Acknowledged, at(10)),
            Some(FtmEvent::RequestPublished {
                response_deadline: at(1_010),
                session_deadline: at(10_010),
            })
        );
        assert_eq!(of.next_deadline(), Some(at(1_010)));
        assert!(rests(&mut of, 1_009));
        assert!(matches!(
            of.service(at(1_010)),
            FtmService::Event(FtmEvent::RequestRetryScheduled { retry_at }) if retry_at == at(1_110)
        ));
        let sent = request(&mut of, 1_110);
        let _ = of.complete(sent, Acknowledged, at(1_110));
        assert!(matches!(
            of.service(at(2_110)),
            FtmService::Event(FtmEvent::Ended)
        ));
        assert_eq!(ended(&mut of).0, FtmEnd::Failed(FtmFailure::NoResponse));
    });
}

/// A deadline past the end of time is that end.
#[test]
fn the_end_of_the_clock_refuses_nothing() {
    requester(|mut of| {
        starts(&mut of, PEER, u64::MAX);
        let sent = request(&mut of, u64::MAX);
        assert_eq!(
            of.complete(sent, Acknowledged, at(u64::MAX)),
            Some(FtmEvent::RequestPublished {
                response_deadline: at(u64::MAX),
                session_deadline: at(u64::MAX),
            })
        );
    });
}

/// Four frames give three exchanges, each with our times of the frame that the next one follows.
#[test]
fn a_session_gives_the_exchanges_that_were_granted() {
    requester(|mut of| {
        asked(&mut of);
        assert_eq!(first(&mut of, 1, GRANTED), FtmHeard::Granted);
        assert_eq!(of.next_deadline(), Some(at(10_010)));
        assert_eq!(next(&mut of, 2, 1), FtmHeard::Exchange);
        assert_eq!(next(&mut of, 3, 2), FtmHeard::Exchange);
        assert_eq!(next(&mut of, 0, 3), FtmHeard::Ended);
        assert_eq!(
            ended(&mut of),
            (FtmEnd::Complete(GRANTED), [1, 2, 3].into())
        );
        let FtmPlace::Ended(done) = of.place() else {
            panic!("until it is read");
        };
        let exchange = done.exchanges()[1];
        assert_eq!((exchange.peer, exchange.local), (follow_up(2), local(2)));
        assert_eq!(
            exchange.round_trip().unwrap().flight,
            FtmSpan::from_picoseconds(300)
        );
        done.read();
        assert!(matches!(of.place(), FtmPlace::Idle(_)));
        // The next session begins with none.
        asked(&mut of);
        assert_eq!(first(&mut of, 1, GRANTED), FtmHeard::Granted);
        assert_eq!(hears_from(&mut of, PEER, (0, None), None), FtmHeard::Ended);
        assert_eq!(ended(&mut of), (FtmEnd::Complete(GRANTED), [].into()));
    });
}

/// One granted frame is the last one, and gives no exchange. One more is too many.
#[test]
fn a_session_of_one_frame_has_no_exchange() {
    let one = FtmAllocation {
        ftms_per_burst: frames(1),
        ..GRANTED
    };
    requester(|mut of| {
        asked(&mut of);
        assert_eq!(first(&mut of, 0, one), FtmHeard::Ended);
        assert_eq!(ended(&mut of), (FtmEnd::Complete(one), [].into()));
    });
    requester(|mut of| {
        asked(&mut of);
        assert_eq!(first(&mut of, 1, one), FtmHeard::Ended);
        assert_eq!(violated(&mut of), FtmViolation::TooManyFrames);
    });
}

/// The last exchange is in the last frame: a frame that has it and a token too is one too many, and so
/// is an exchange behind it.
#[test]
fn more_frames_than_granted_end_the_session() {
    requester(|mut of| {
        asked(&mut of);
        let two = FtmAllocation {
            ftms_per_burst: frames(2),
            ..GRANTED
        };
        let _ = first(&mut of, 1, two);
        assert_eq!(next(&mut of, 2, 1), FtmHeard::Ended);
        assert_eq!(violated(&mut of), FtmViolation::TooManyFrames);
        assert_eq!(ended(&mut of).1, []);
    });
}

/// The peer missed our Ack and sends the frame again with the next token: the same times are no
/// second exchange, and the frame's own times are those of the new one.
#[test]
fn a_frame_sent_again_gives_no_second_exchange() {
    requester(|mut of| {
        asked(&mut of);
        assert_eq!(first(&mut of, 254, GRANTED), FtmHeard::Granted);
        assert_eq!(first(&mut of, 255, GRANTED), FtmHeard::Granted);
        assert_eq!(next(&mut of, 1, 255), FtmHeard::Exchange);
        assert_eq!(next(&mut of, 2, 255), FtmHeard::Repeated);
        assert_eq!(next(&mut of, 0, 2), FtmHeard::Ended);
        assert_eq!(ended(&mut of), (FtmEnd::Complete(GRANTED), [255, 2].into()));
        let FtmPlace::Ended(done) = of.place() else {
            panic!("until it is read");
        };
        let locals = done.exchanges().iter().map(|exchange| exchange.local);
        assert!(locals.eq([local(255), local(2)]));
    });
}

/// The very same frame changes nothing. A frame is known by what it says and not by its token alone,
/// which comes round.
#[test]
fn the_same_frame_twice_is_a_duplicate() {
    requester(|mut of| {
        asked(&mut of);
        let _ = first(&mut of, 1, GRANTED);
        assert_eq!(first(&mut of, 1, GRANTED), FtmHeard::Duplicate);
        let _ = next(&mut of, 2, 1);
        assert_eq!(next(&mut of, 2, 1), FtmHeard::Duplicate);
        assert_eq!(next(&mut of, 2, 2), FtmHeard::Exchange);
        assert_eq!(next(&mut of, 0, 2), FtmHeard::Ended);
        assert_eq!(
            ended(&mut of),
            (FtmEnd::Complete(GRANTED), [1, 2, 2].into())
        );
    });
}

/// A frame of an exchange that is over, or of none, changes nothing.
#[test]
fn a_frame_that_follows_neither_of_the_last_two_is_stale() {
    requester(|mut of| {
        asked(&mut of);
        assert_eq!(next(&mut of, 2, 1), FtmHeard::Stale, "no session began");
        let _ = first(&mut of, 1, GRANTED);
        assert_eq!(hears_from(&mut of, PEER, (2, None), None), FtmHeard::Stale);
        let _ = next(&mut of, 2, 1);
        assert_eq!(next(&mut of, 3, 9), FtmHeard::Stale);
        for changed in [
            FtmFollowUp {
                departure: ps(1),
                ..follow_up(1)
            },
            FtmFollowUp {
                departure_error: FtmErrorExponent::new(U8::ZERO),
                ..follow_up(1)
            },
            FtmFollowUp {
                time_base: FtmTimeBase::Broken,
                ..follow_up(1)
            },
            FtmFollowUp {
                ack_arrival: None,
                ..follow_up(1)
            },
            FtmFollowUp {
                ack_arrival_error: FtmErrorExponent::new(U8::ZERO),
                ..follow_up(1)
            },
        ] {
            let heard = hears_from(&mut of, PEER, (3, Some(changed)), None);
            assert_eq!(heard, FtmHeard::Stale, "{changed:?}");
        }
        assert_eq!(next(&mut of, 0, 1), FtmHeard::Stale, "that one is over");
        assert_eq!(next(&mut of, 3, 2), FtmHeard::Exchange);
    });
}

/// We missed frames, which the peer sent again with the next tokens (IEEE Std 802.11-2024,
/// 11.21.6.4.2.1): of the first frame, of one behind it and of the last. No exchange is lost, since each
/// frame names the one that its times are of.
#[test]
fn a_frame_that_was_missed_loses_no_exchange() {
    requester(|mut of| {
        asked(&mut of);
        assert_eq!(first(&mut of, 1, GRANTED), FtmHeard::Granted);
        assert_eq!(first(&mut of, 4, GRANTED), FtmHeard::Granted);
        assert_eq!(next(&mut of, 6, 4), FtmHeard::Exchange);
        assert_eq!(next(&mut of, 9, 4), FtmHeard::Repeated);
        assert_eq!(next(&mut of, 200, 9), FtmHeard::Exchange);
        assert_eq!(next(&mut of, 0, 200), FtmHeard::Ended);
        assert_eq!(
            ended(&mut of),
            (FtmEnd::Complete(GRANTED), [4, 9, 200].into())
        );
    });
}

/// The peer gives more frames than it was asked for: the session is complete with the last exchange
/// that has room, and what the peer still sends is stale.
#[test]
fn a_session_is_complete_when_its_room_is_full() {
    let more = FtmAllocation {
        ftms_per_burst: frames(31),
        ..GRANTED
    };
    requester(|mut of| {
        asked(&mut of);
        assert_eq!(first(&mut of, 1, more), FtmHeard::Granted);
        assert_eq!(next(&mut of, 2, 1), FtmHeard::Exchange);
        assert_eq!(next(&mut of, 3, 2), FtmHeard::Exchange);
        assert_eq!(next(&mut of, 4, 3), FtmHeard::Ended);
        assert_eq!(next(&mut of, 5, 4), FtmHeard::Stale);
        assert_eq!(ended(&mut of), (FtmEnd::Complete(more), [1, 2, 3].into()));
        assert!(
            rests(&mut of, 90_000) && of.next_deadline().is_none(),
            "no time runs out"
        );
    });
    // Without any room the grant is all of it.
    let mut room = FtmRoom::<0>::EMPTY;
    let values = FtmPolicyValues {
        ftms_per_burst: frames(1),
        ..VALUES
    };
    let mut of = FtmRequester::new(&mut room, FtmPolicy::new(values).unwrap());
    let FtmPlace::Idle(idle) = of.place() else {
        panic!("no session runs");
    };
    idle.start(peer(PEER), at(0));
    let FtmService::Transmit(sent) = of.service(at(0)) else {
        panic!("the request is due");
    };
    let _ = of.complete(sent, Acknowledged, at(0));
    let mut body = [0; 31];
    let element = FtmResponse::Granted(more).encode_element();
    body[..20].copy_from_slice(&encode_measurement(Some(token(1)), None));
    body[20..].copy_from_slice(&element);
    let frame = FtmMeasurement::decode_body(&body).unwrap();
    let heard = of.on_measurement(peer(PEER), &frame, local(1), at(20));
    assert_eq!(heard, FtmHeard::Ended);
    let FtmPlace::Ended(done) = of.place() else {
        panic!("it is complete");
    };
    assert_eq!(
        (done.end(), done.exchanges()),
        (FtmEnd::Complete(more), &[][..])
    );
}

/// The answer comes again only as it was, in a frame that has a token and follows none, and before an
/// exchange.
#[test]
fn an_answer_comes_again_only_as_it_was() {
    let answer = Some(FtmResponse::Granted(GRANTED));
    let other = Some(FtmResponse::Granted(FtmAllocation {
        ftms_per_burst: frames(3),
        ..GRANTED
    }));
    for (behind, tokens, response) in [
        (false, (2, None), other),
        (false, (2, None), Some(FtmResponse::Incapable)),
        (false, (0, None), answer),
        (false, (2, Some(follow_up(1))), answer),
        (true, (3, None), answer),
    ] {
        requester(|mut of| {
            asked(&mut of);
            let _ = first(&mut of, 1, GRANTED);
            if behind {
                let _ = next(&mut of, 2, 1);
            }
            let heard = hears_from(&mut of, PEER, tokens, response);
            assert_eq!(heard, FtmHeard::Ended, "{tokens:?}");
            assert_eq!(violated(&mut of), FtmViolation::OtherResponse);
        });
    }
}

/// A peer that refuses ends the session with its reason, and one that says nothing of it too.
#[test]
fn a_refusal_ends_the_session() {
    let after = RetryAfter::new(U8::constant::<9>());
    for (response, failure) in [
        (Some(FtmResponse::Incapable), FtmFailure::PeerIncapable),
        (
            Some(FtmResponse::Failed(after)),
            FtmFailure::PeerFailed(after),
        ),
        (None, FtmFailure::Violation(FtmViolation::NoResponse)),
    ] {
        requester(|mut of| {
            asked(&mut of);
            assert_eq!(
                hears_from(&mut of, PEER, (1, None), response),
                FtmHeard::Ended
            );
            assert_eq!(ended(&mut of).0, FtmEnd::Failed(failure));
        });
    }
}

/// What the peer grants is as the request bounds it: more frames and a longer burst are the peer's to
/// give. What was asked without a preference is bounded by nothing.
#[test]
fn a_grant_is_as_the_request_bounds_it() {
    use FtmFormatAndBandwidth::{HtMixed20Mhz, HtMixed40Mhz, NonHt20Mhz};
    let shorter = FtmAllocation {
        burst_duration: FtmBurstDuration::Millis4,
        min_delta: Some(delta(3)),
        ftms_per_burst: frames(2),
        ..GRANTED
    };
    let no_preference = FtmPolicyValues {
        burst_duration: None,
        min_delta: None,
        format: FtmRequestFormat::Any,
        ..VALUES
    };
    let with = |change: fn(&mut FtmAllocation)| {
        let mut granted = GRANTED;
        change(&mut granted);
        granted
    };
    for (granted, asked_for, any) in [
        (GRANTED, true, true),
        (shorter, true, true),
        (with(|of| of.min_delta = Some(delta(1))), false, true),
        (with(|of| of.min_delta = None), false, true),
        (
            with(|of| of.burst_duration = FtmBurstDuration::Millis128),
            true,
            true,
        ),
        (with(|of| of.format_and_bandwidth = NonHt20Mhz), false, true),
        (
            with(|of| of.format_and_bandwidth = HtMixed20Mhz),
            true,
            true,
        ),
        (
            with(|of| of.format_and_bandwidth = HtMixed40Mhz),
            false,
            false,
        ),
        (with(|of| of.ftms_per_burst = frames(5)), true, true),
        (with(|of| of.asap = FtmAsap::AtPartialTsf), false, false),
        (
            with(|of| of.asap_capable = FtmAsapCapability::Incapable),
            false,
            false,
        ),
        (
            with(|of| of.bursts = BurstsExponent::new(U8::constant::<1>())),
            false,
            false,
        ),
        (
            with(|of| of.first_burst = PartialTsf::from_field(u16::MAX)),
            true,
            true,
        ),
    ] {
        for (values, admitted) in [(VALUES, asked_for), (no_preference, any)] {
            of(values, |mut of| {
                asked(&mut of);
                let heard = first(&mut of, 1, granted);
                if admitted {
                    assert_eq!(heard, FtmHeard::Granted, "{granted:?}");
                } else {
                    assert_eq!(heard, FtmHeard::Ended, "{granted:?}");
                    assert_eq!(violated(&mut of), FtmViolation::OtherSession);
                }
            });
        }
    }
    let non_ht = FtmPolicyValues {
        format: FtmRequestFormat::NonHt20Mhz,
        ..VALUES
    };
    for (format_and_bandwidth, heard) in [
        (NonHt20Mhz, FtmHeard::Granted),
        (HtMixed20Mhz, FtmHeard::Ended),
    ] {
        of(non_ht, |mut of| {
            asked(&mut of);
            let granted = FtmAllocation {
                format_and_bandwidth,
                ..GRANTED
            };
            assert_eq!(first(&mut of, 1, granted), heard);
        });
    }
}

/// A session that its peer does not end is over at its time, by the clock and by a frame alike, and
/// keeps its exchanges.
#[test]
fn a_session_ends_at_its_time() {
    for by_a_frame in [false, true] {
        requester(|mut of| {
            asked(&mut of);
            let _ = first(&mut of, 1, GRANTED);
            let _ = next(&mut of, 2, 1);
            assert!(rests(&mut of, 10_009));
            if by_a_frame {
                let body = encode_measurement(Some(token(3)), Some(follow_up(2)));
                let frame = FtmMeasurement::decode_body(&body).unwrap();
                let heard = of.on_measurement(peer(PEER), &frame, local(3), at(10_010));
                assert_eq!(heard, FtmHeard::Ended);
            } else {
                assert!(matches!(
                    of.service(at(10_010)),
                    FtmService::Event(FtmEvent::Ended)
                ));
            }
            let end = FtmEnd::Failed(FtmFailure::TimedOut);
            assert_eq!(ended(&mut of), (end, [1].into()));
            assert!(rests(&mut of, 90_000) && of.next_deadline().is_none());
        });
    }
}

/// Another station's frame is none of the session's, and one that comes to no session changes nothing.
#[test]
fn a_frame_is_of_its_peer_and_of_a_session_that_waits() {
    let answer = Some(FtmResponse::Granted(GRANTED));
    requester(|mut of| {
        let stale = |of: &mut Requester<'_>| {
            assert_eq!(first(of, 1, GRANTED), FtmHeard::Stale);
        };
        stale(&mut of);
        starts(&mut of, PEER, 10);
        stale(&mut of);
        let sent = request(&mut of, 10);
        let nothing = hears_from(&mut of, PEER, (1, None), None);
        assert_eq!(nothing, FtmHeard::Stale, "it answers no request");
        let _ = of.complete(sent, Acknowledged, at(10));
        let foreign = hears_from(&mut of, PEER + 1, (1, None), answer);
        assert_eq!(foreign, FtmHeard::Foreign);
        assert_eq!(first(&mut of, 1, GRANTED), FtmHeard::Granted);
        assert_eq!(hears_from(&mut of, PEER, (0, None), None), FtmHeard::Ended);
        stale(&mut of);
    });
}

fn cancels(of: &mut Requester<'_>) {
    let FtmPlace::Runs(running) = of.place() else {
        panic!("a session runs");
    };
    running.cancel();
}

/// A session that is cancelled ends at once with what it has, unless its request is out.
#[test]
fn a_cancelled_session_keeps_its_exchanges() {
    for stage in 0..3 {
        requester(|mut of| {
            if stage == 0 {
                starts(&mut of, PEER, 10);
            } else {
                asked(&mut of);
            }
            if stage == 2 {
                let _ = first(&mut of, 1, GRANTED);
                let _ = next(&mut of, 2, 1);
            }
            cancels(&mut of);
            let exchanges = if stage == 2 { [1].into() } else { [].into() };
            assert_eq!(ended(&mut of), (FtmEnd::Cancelled, exchanges));
        });
    }
}

/// A session is cancelled while its request is out: it is busy until that comes back, however it did,
/// and no request goes behind it.
#[test]
fn a_cancelled_session_ends_with_its_request() {
    for came in [Some(Acknowledged), Some(Unacknowledged), None] {
        requester(|mut of| {
            starts(&mut of, PEER, 0);
            let sent = request(&mut of, 0);
            cancels(&mut of);
            assert!(matches!(of.place(), FtmPlace::Runs(_)));
            assert!(rests(&mut of, 90_000));
            match came {
                Some(outcome) => {
                    assert_eq!(of.complete(sent, outcome, at(0)), Some(FtmEvent::Ended));
                }
                None => assert_eq!(of.not_sent(sent), Some(FtmEvent::Ended)),
            }
            assert_eq!(ended(&mut of).0, FtmEnd::Cancelled);
        });
    }
}

/// The peer's frames may be read before the request comes back, the first one and those behind it. The
/// session measures, whatever comes back, and is not asked for again.
#[test]
fn an_answer_may_come_before_its_request_is_back() {
    for came in [Some(Acknowledged), Some(Unacknowledged), None] {
        for ends in [false, true] {
            requester(|mut of| {
                starts(&mut of, PEER, 0);
                let sent = request(&mut of, 0);
                assert_eq!(first(&mut of, 1, GRANTED), FtmHeard::Granted);
                assert_eq!(next(&mut of, 2, 1), FtmHeard::Exchange);
                if ends {
                    assert_eq!(next(&mut of, 0, 2), FtmHeard::Ended);
                }
                assert!(matches!(of.place(), FtmPlace::Runs(_)));
                assert!(
                    rests(&mut of, 90_000) && of.next_deadline().is_none(),
                    "it is out"
                );
                let back = match came {
                    Some(outcome) => of.complete(sent, outcome, at(30)),
                    None => of.not_sent(sent),
                };
                if ends {
                    assert_eq!(back, Some(FtmEvent::Ended));
                } else {
                    // Its time runs from the first frame, which was read at 20.
                    let session_deadline = at(10_020);
                    assert_eq!(back, Some(FtmEvent::Measures { session_deadline }));
                    assert_eq!(of.next_deadline(), Some(session_deadline));
                    assert_eq!(next(&mut of, 0, 2), FtmHeard::Ended);
                }
                assert_eq!(ended(&mut of), (FtmEnd::Complete(GRANTED), [1, 2].into()));
            });
        }
    }
}

/// A session that is refused or cancelled behind an early answer ends with its request, once.
#[test]
fn an_answered_session_ends_with_its_request() {
    for refused in [false, true] {
        requester(|mut of| {
            starts(&mut of, PEER, 0);
            let sent = request(&mut of, 0);
            let end = if refused {
                let response = Some(FtmResponse::Incapable);
                assert_eq!(
                    hears_from(&mut of, PEER, (1, None), response),
                    FtmHeard::Ended
                );
                cancels(&mut of);
                FtmEnd::Failed(FtmFailure::PeerIncapable)
            } else {
                let _ = first(&mut of, 1, GRANTED);
                cancels(&mut of);
                FtmEnd::Cancelled
            };
            assert_eq!(first(&mut of, 1, GRANTED), FtmHeard::Stale);
            assert_eq!(
                of.complete(sent, Acknowledged, at(30)),
                Some(FtmEvent::Ended)
            );
            assert_eq!(ended(&mut of).0, end);
        });
    }
}

#[test]
fn a_request_that_the_hardware_refuses_ends_the_session() {
    requester(|mut of| {
        starts(&mut of, PEER, 0);
        let sent = request(&mut of, 0);
        assert_eq!(of.not_sent(sent), Some(FtmEvent::Ended));
        let end = FtmEnd::Failed(FtmFailure::HardwareRefused);
        assert_eq!(ended(&mut of).0, end);
    });
}

/// A request of another requester changes no session that has none out.
#[test]
fn a_request_of_another_requester_changes_nothing() {
    let (mut one, mut two) = (FtmRoom::EMPTY, FtmRoom::EMPTY);
    let mut one: Requester<'_> = FtmRequester::new(&mut one, policy(VALUES));
    let mut two: Requester<'_> = FtmRequester::new(&mut two, policy(VALUES));
    asked(&mut two);
    let deadline = two.next_deadline();
    starts(&mut one, PEER, 0);
    let sent = request(&mut one, 0);
    assert_eq!(two.complete(sent, Unacknowledged, at(0)), None);
    let sent = FtmTransmission {
        body: [0; FTM_INITIAL_REQUEST_BODY_LEN],
        of: PhantomData,
    };
    assert_eq!(two.not_sent(sent), None);
    assert_eq!(two.next_deadline(), deadline);
}

/// The way is what the peer waited less what we held, over a wrap of either counter. Times that say no
/// such thing say why.
#[test]
fn an_exchange_says_the_way_or_why_not() {
    const ROUND: u64 = 1 << 48;
    let exchange = |departure: u64, ack_arrival: u64, arrival: u64, ack_departure: u64| {
        let peer = FtmFollowUp {
            departure: ps(departure),
            ack_arrival: Some(ps(ack_arrival)),
            ..follow_up(1)
        };
        let local = FtmLocalTimes {
            arrival: ps(arrival),
            ack_departure: ps(ack_departure),
        };
        FtmExchange { peer, local }
    };
    let picoseconds = |of: FtmRoundTrip| {
        (
            of.peer.picoseconds(),
            of.local.picoseconds(),
            of.flight.picoseconds(),
        )
    };
    for (exchange, expected) in [
        (exchange(1_000, 1_400, 100, 200), Ok((400, 100, 300))),
        (exchange(ROUND - 10, 20, 100, 110), Ok((30, 10, 20))),
        (exchange(0, 30, ROUND - 5, 5), Ok((30, 10, 20))),
        (exchange(0, 10, 0, 10), Ok((10, 10, 0))),
        (exchange(0, 9, 0, 10), Err(FtmNoRoundTrip::Negative)),
        (
            exchange(1, 0, 0, 0),
            Err(FtmNoRoundTrip::PeerTimesAreNoSpan),
        ),
        (
            exchange(0, 9, 1, 0),
            Err(FtmNoRoundTrip::LocalTimesAreNoSpan),
        ),
    ] {
        assert_eq!(exchange.round_trip().map(picoseconds), expected);
    }
    let whole = exchange(0, 20, 0, 10);
    let unmeasured = FtmExchange {
        peer: FtmFollowUp {
            ack_arrival: None,
            ..whole.peer
        },
        ..whole
    };
    assert_eq!(unmeasured.round_trip(), Err(FtmNoRoundTrip::AckNotMeasured));
    let broken = FtmExchange {
        peer: FtmFollowUp {
            time_base: FtmTimeBase::Broken,
            ..whole.peer
        },
        ..whole
    };
    assert_eq!(broken.round_trip(), Err(FtmNoRoundTrip::PeerClockBroke));
}

/// An exchange whose Ack the peer did not measure is one of the session: it goes on, and the exchange
/// says no way.
#[test]
fn an_unmeasured_ack_does_not_end_the_session() -> Result<(), FtmWireError> {
    let mut body = encode_measurement(Some(token(2)), Some(follow_up(1)));
    body[18] |= 0x20;
    let unmeasured = FtmMeasurement::decode_body(&body)?;
    requester(|mut of| {
        asked(&mut of);
        let _ = first(&mut of, 1, GRANTED);
        let heard = of.on_measurement(peer(PEER), &unmeasured, local(2), at(20));
        assert_eq!(heard, FtmHeard::Exchange);
        assert_eq!(next(&mut of, 0, 2), FtmHeard::Ended);
        let FtmPlace::Ended(ended) = of.place() else {
            panic!("it is complete");
        };
        let ways = ended.exchanges().iter().map(|of| of.round_trip().is_ok());
        assert!(ways.eq([false, true]));
    });
    Ok(())
}
