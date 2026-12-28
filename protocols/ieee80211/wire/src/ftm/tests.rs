use super::*;
use std::vec::Vec;

const REQUEST: FtmRequestParameters = FtmRequestParameters {
    bursts: Some(RequestedBursts::SINGLE),
    burst_duration: Some(FtmBurstDuration::Millis8),
    min_delta: Some(MinDeltaFtm::new(NonZeroU8::new(2).unwrap())),
    first_burst: None,
    asap: FtmAsap::AsSoonAsPossible,
    ftms_per_burst: Some(FtmsPerBurst::constant::<8>()),
    format_and_bandwidth: Some(FtmFormatAndBandwidth::HtMixed20Mhz),
    burst_period: BurstPeriod::NONE,
};

const ALLOCATION: FtmAllocation = FtmAllocation {
    bursts: BurstsExponent::SINGLE,
    burst_duration: FtmBurstDuration::Millis8,
    min_delta: Some(MinDeltaFtm::new(NonZeroU8::new(3).unwrap())),
    first_burst: PartialTsf::from_field(0x1234),
    asap_capable: FtmAsapCapability::Capable,
    asap: FtmAsap::AsSoonAsPossible,
    ftms_per_burst: FtmsPerBurst::constant::<8>(),
    format_and_bandwidth: FtmFormatAndBandwidth::HtMixed20Mhz,
    burst_period: BurstPeriod::NONE,
};

const GRANTED: [u8; FTM_PARAMETERS_ELEMENT_LEN] = [
    0xce, 0x09, 0x01, 0x70, 0x03, 0x34, 0x12, 0x46, 0x24, 0x00, 0x00,
];

const FOLLOW_UP: FtmFollowUp = FtmFollowUp {
    token: token(1),
    departure: at(0x0102_0304_0506),
    departure_error: FtmErrorExponent::new(U8::constant::<4>()),
    time_base: FtmTimeBase::Continuous,
    ack_arrival: Some(at(0x0a0b_0c0d_0e0f)),
    ack_arrival_error: FtmErrorExponent::new(U8::constant::<5>()),
};

const fn token(value: u8) -> FtmDialogToken {
    FtmDialogToken::new(NonZeroU8::new(value).unwrap())
}

const fn at<C>(picoseconds: u64) -> FtmInstant<C> {
    match U64::new(picoseconds) {
        Ok(picoseconds) => FtmInstant::new(picoseconds),
        Err(_) => panic!("48 bits"),
    }
}

/// `element` with `subelements` behind its fields.
fn longer(element: [u8; FTM_PARAMETERS_ELEMENT_LEN], subelements: &[u8]) -> Vec<u8> {
    let mut longer = element.to_vec();
    longer.extend_from_slice(subelements);
    longer[1] += u8::try_from(subelements.len()).unwrap();
    longer
}

#[test]
fn a_request_is_its_octets_both_ways() {
    let body = encode_initial_request(REQUEST);
    let element = [
        0xce, 0x09, 0x00, 0x70, 0x02, 0x00, 0x00, 0x45, 0x24, 0x00, 0x00,
    ];
    assert_eq!(body[..3], [4, 32, 1]);
    assert_eq!(body[3..], element);
    let read = FtmRequest::decode_body(&body).unwrap();
    assert_eq!(read.trigger, FtmTrigger::StartOrContinue);
    assert_eq!(read.information_elements, element);
    assert_eq!(read.parameters, Some(REQUEST));
    // A period is of several bursts alone.
    let period = FtmRequestParameters {
        burst_period: BurstPeriod::new(0x0102),
        ..REQUEST
    };
    assert_eq!(period.encode_element(), REQUEST.encode_element());
    let several = FtmRequestParameters {
        bursts: Some(RequestedBursts::new(Index::constant::<14>())),
        first_burst: Some(PartialTsf::from_field(u16::MAX)),
        asap: FtmAsap::AtPartialTsf,
        ..period
    };
    let element = several.encode_element();
    assert_eq!(element[9..], [2, 1]);
    assert_eq!(FtmRequestParameters::decode_element(&element), Ok(several));
}

/// Each field without a preference has its own code.
#[test]
fn a_request_without_a_preference_says_so() {
    let none = FtmRequestParameters {
        bursts: None,
        burst_duration: None,
        min_delta: None,
        first_burst: None,
        asap: FtmAsap::AtPartialTsf,
        ftms_per_burst: None,
        format_and_bandwidth: None,
        burst_period: BurstPeriod::NONE,
    };
    let element = none.encode_element();
    assert_eq!(element, [0xce, 9, 0, 0xff, 0, 0, 0, 0x01, 0, 0, 0]);
    assert_eq!(FtmRequestParameters::decode_element(&element), Ok(none));
}

/// What is reserved in a request says nothing: its status, the bit of secure ranging, ASAP Capable, the
/// EDMG priority, the time it has no preference of, and a single burst's period.
#[test]
fn what_is_reserved_in_a_request_is_read_over() {
    let mut element = REQUEST.encode_element();
    element[2] = 0xff;
    element[5] = 0x55;
    element[6] = 0x55;
    element[7] |= 0x02;
    element[8] |= 0x03;
    element[9] = 7;
    assert_eq!(FtmRequestParameters::decode_element(&element), Ok(REQUEST));
}

#[test]
fn an_answer_is_its_octets_both_ways() {
    let granted = FtmResponse::Granted(ALLOCATION);
    assert_eq!(granted.encode_element(), GRANTED);
    assert_eq!(FtmResponse::decode_element(&GRANTED), Ok(granted));
    let other = FtmResponse::Granted(FtmAllocation {
        bursts: BurstsExponent::new(U8::ONES),
        min_delta: None,
        asap_capable: FtmAsapCapability::Incapable,
        asap: FtmAsap::AtPartialTsf,
        burst_period: BurstPeriod::new(1),
        ..ALLOCATION
    });
    assert_eq!(
        FtmResponse::decode_element(&other.encode_element()),
        Ok(other)
    );
    for (refusal, status) in [
        (FtmResponse::Incapable, 0x02),
        (
            FtmResponse::Failed(RetryAfter::new(U8::constant::<17>())),
            0x47,
        ),
        (FtmResponse::Failed(RetryAfter::new(U8::ONES)), 0x7f),
    ] {
        let element = refusal.encode_element();
        assert_eq!(element, [0xce, 9, status, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(FtmResponse::decode_element(&element), Ok(refusal));
    }
    assert_eq!(
        RetryAfter::new(U8::constant::<17>()).span::<()>(),
        DomainDuration::from_secs(17)
    );
}

/// What is reserved in an answer says nothing, and what follows its fields is read over.
#[test]
fn what_is_reserved_in_an_answer_is_read_over() {
    let mut element = GRANTED;
    element[2] |= 0xfc;
    element[7] |= 0x01;
    element[8] |= 0x03;
    element[10] = 9;
    let granted = Ok(FtmResponse::Granted(ALLOCATION));
    assert_eq!(FtmResponse::decode_element(&element), granted);
    assert_eq!(
        FtmResponse::decode_element(&longer(GRANTED, &[221, 1, 0])),
        granted
    );
    // A refusal says nothing but itself: no other field is read.
    let mut refusal = [0xff; FTM_PARAMETERS_ELEMENT_LEN];
    refusal[..3].copy_from_slice(&[0xce, 9, 0xfe]);
    assert_eq!(
        FtmResponse::decode_element(&refusal),
        Ok(FtmResponse::Incapable)
    );
}

/// An answer that grants a session names each of what only a request leaves open.
#[test]
fn an_answer_that_names_no_session_is_refused() {
    let with = |octet: usize, value: u8| {
        let mut element = GRANTED;
        element[octet] = value;
        FtmResponse::decode_element(&element)
    };
    for (octet, value, error) in [
        (0, 0xcd, FtmParameterError::WrongElementId),
        (1, 8, FtmParameterError::WrongElementLength),
        (1, 10, FtmParameterError::WrongElementLength),
        (2, 0, FtmParameterError::ReservedStatus),
        (3, 0xf0, FtmParameterError::ResponseNoPreference),
        (3, 0x10, FtmParameterError::InvalidBurstDuration),
        (3, 0xc0, FtmParameterError::InvalidBurstDuration),
        (7, 0x06, FtmParameterError::ResponseNoPreference),
        (8, 0x00, FtmParameterError::ResponseNoPreference),
        (8, 0x04, FtmParameterError::InvalidFormatAndBandwidth),
    ] {
        assert_eq!(with(octet, value), Err(error), "{octet}: {value:#04x}");
    }
    let mut short = GRANTED[..10].to_vec();
    short[1] = 8;
    for element in [&short[..], &[0xce], &[]] {
        assert_eq!(
            FtmResponse::decode_element(element),
            Err(FtmParameterError::WrongElementLength)
        );
    }
}

#[test]
fn a_measurement_is_its_octets_both_ways() {
    let body = encode_measurement(Some(token(2)), Some(FOLLOW_UP));
    assert_eq!(
        body,
        [
            4, 33, 2, 1, 6, 5, 4, 3, 2, 1, 0x0f, 0x0e, 0x0d, 0x0c, 0x0b, 0x0a, 4, 0, 5, 0
        ]
    );
    let read = FtmMeasurement::decode_body(&body).unwrap();
    assert_eq!(read.dialog_token, Some(token(2)));
    assert_eq!(read.follow_up, Some(FOLLOW_UP));
    assert_eq!((read.information_elements, read.response), (&[][..], None));

    let broken = FtmFollowUp {
        time_base: FtmTimeBase::Broken,
        ack_arrival: None,
        ..FOLLOW_UP
    };
    let body = encode_measurement(None, Some(broken));
    assert_eq!(body[10..], [0, 0, 0, 0, 0, 0, 4, 0x80, 0x25, 0]);
    let read = FtmMeasurement::decode_body(&body).unwrap();
    assert_eq!((read.dialog_token, read.follow_up), (None, Some(broken)));
}

/// The reserved bits of a frame's errors say nothing, nor does anything of the times of a frame that
/// follows none. An arrival is valid by the one value that says so.
#[test]
fn what_is_reserved_in_a_measurement_is_read_over() {
    let mut body = encode_measurement(Some(token(2)), Some(FOLLOW_UP));
    body[16] |= 0xe0;
    body[17] |= 0x7f;
    body[18] |= 0x80;
    body[19] = 0xff;
    let read = |body: &[u8]| FtmMeasurement::decode_body(body).unwrap().follow_up;
    assert_eq!(read(&body), Some(FOLLOW_UP));
    for validity in 1..4 {
        let mut invalid = body;
        invalid[18] |= validity << 5;
        let arrival = read(&invalid).unwrap().ack_arrival;
        assert_eq!(arrival, None, "{validity}");
    }
    let mut initial = [0xff; FTM_MEASUREMENT_PREFIX_LEN];
    initial[..4].copy_from_slice(&[4, 33, 1, 0]);
    let mut initial = initial.to_vec();
    initial.extend_from_slice(&GRANTED);
    let initial = FtmMeasurement::decode_body(&initial).unwrap();
    assert_eq!(
        (initial.dialog_token, initial.follow_up),
        (Some(token(1)), None)
    );
    assert_eq!(initial.response, Some(FtmResponse::Granted(ALLOCATION)));
}

/// The parameters are found among other elements, once. An element cut short is refused, wherever.
#[test]
fn elements_are_whole_and_the_parameters_are_one() {
    let body = |elements: &[&[u8]]| {
        let mut body = encode_measurement(Some(token(1)), None).to_vec();
        for element in elements {
            body.extend_from_slice(element);
        }
        body
    };
    let read =
        |elements: &[&[u8]]| FtmMeasurement::decode_body(&body(elements)).map(|read| read.response);
    let other: &[u8] = &[221, 2, 1, 2];
    let granted = Some(FtmResponse::Granted(ALLOCATION));
    assert_eq!(read(&[other, &GRANTED, other]), Ok(granted));
    assert_eq!(read(&[other]), Ok(None));
    let twice = Err(FtmWireError::DuplicateParametersElement);
    assert_eq!(read(&[&GRANTED, &GRANTED]), twice);
    let cut = Err(FtmWireError::MalformedInformationElement);
    assert_eq!(read(&[&GRANTED, &[221, 1]]), cut);
    assert_eq!(read(&[&GRANTED, &[221]]), cut);
    assert_eq!(
        read(&[&[0xce, 1, 1]]),
        Err(FtmWireError::Parameters(
            FtmParameterError::WrongElementLength
        ))
    );
}

#[test]
fn a_body_is_of_its_category_and_action() {
    let body = encode_measurement(None, None);
    let request = encode_request_trigger(FtmTrigger::Stop);
    assert!(FtmMeasurement::decode_body(&body).is_ok());
    for (octet, error) in [
        (0, FtmWireError::WrongCategory),
        (1, FtmWireError::WrongPublicAction),
    ] {
        let mut other = body;
        other[octet] ^= 1;
        assert_eq!(FtmMeasurement::decode_body(&other), Err(error));
        let mut other = request;
        other[octet] ^= 1;
        assert_eq!(FtmRequest::decode_body(&other), Err(error));
    }
    for length in 0..body.len() {
        let short = FtmMeasurement::decode_body(&body[..length]);
        assert_eq!(short, Err(FtmWireError::BodyTooShort));
    }
    for trigger in [FtmTrigger::Stop, FtmTrigger::StartOrContinue] {
        let body = encode_request_trigger(trigger);
        let read = FtmRequest::decode_body(&body).unwrap();
        assert_eq!((read.trigger, read.parameters), (trigger, None));
    }
    assert_eq!(
        FtmRequest::decode_body(&[4, 32, 2]),
        Err(FtmWireError::ReservedTrigger)
    );
}

/// A difference is of one clock, over its round, and only of what is less than half a round.
#[test]
fn a_time_passes_forward_and_over_the_round() {
    const ROUND: u64 = 1 << 48;
    let since = |later: u64, earlier: u64| {
        at::<FtmInitiatorClock>(later)
            .since(at(earlier))
            .map(FtmSpan::picoseconds)
    };
    assert_eq!(since(120, 100), Some(20));
    assert_eq!(since(100, 100), Some(0));
    assert_eq!(since(20, ROUND - 10), Some(30));
    assert_eq!(since(ROUND / 2 - 1, 0), Some(ROUND / 2 - 1));
    assert_eq!(since(ROUND / 2, 0), None);
    assert_eq!(since(100, 120), None);
    let span = FtmSpan::<FtmInitiatorClock>::from_picoseconds;
    assert_eq!(span(30).checked_sub(span(10)), Some(span(20)));
    assert_eq!(span(10).checked_sub(span(30)), None);
}

/// Zero names no bound, 1 to 30 double it from a picosecond on, and 31 has no end.
#[test]
fn an_error_is_bounded_by_its_exponent() {
    let bound =
        |exponent| FtmErrorExponent::new(U8::new(exponent).unwrap()).bound::<FtmResponderClock>();
    let span = FtmSpan::from_picoseconds;
    assert_eq!(bound(0), FtmErrorBound::Unknown);
    assert_eq!(bound(1), FtmErrorBound::Within(span(1)));
    assert_eq!(bound(2), FtmErrorBound::Within(span(2)));
    assert_eq!(bound(30), FtmErrorBound::Within(span(1 << 29)));
    assert_eq!(bound(31), FtmErrorBound::AtLeast(span(1 << 30)));
}

/// The field is bits 25 to 10 of a TSF. A sender names a time ahead over the field's round, no farther
/// than its receiver can tell from one that passed.
#[test]
fn a_partial_tsf_is_named_ahead_alone() {
    let tsf = TsfInstant::from_micros;
    for (micros, field) in [
        (1_023, 0),
        (1_024, 1),
        (0xffff << 10, 0xffff),
        (1 << 26, 0),
        (0x0123_4567_89ab_cdef, 0x6af3),
    ] {
        assert_eq!(PartialTsf::of(tsf(micros)), PartialTsf::from_field(field));
    }
    let ahead = |units| PartialTsf::ahead_of(tsf(10 << 10), TimeUnits::new(units));
    assert_eq!(ahead(0), Some(PartialTsf::from_field(10)));
    assert_eq!(ahead(63_487), Some(PartialTsf::from_field(63_497)));
    assert_eq!(ahead(63_488), None);
    let late = PartialTsf::ahead_of(tsf(0xffff << 10), TimeUnits::new(3));
    assert_eq!(late, Some(PartialTsf::from_field(2)));
}

#[test]
fn a_dialog_token_is_followed_by_the_next_that_is_not_zero() {
    assert_eq!(token(1).next(), token(2));
    assert_eq!(token(255).next(), token(1));
    assert_eq!(token(7).value().get(), 7);
}

#[test]
fn the_fields_are_their_times() {
    let micros = DomainDuration::<()>::from_micros;
    let units = |units| MinDeltaFtm::new(NonZeroU8::new(units).unwrap());
    assert_eq!(units(3).span(), micros(300));
    assert_eq!(units(255).span(), micros(25_500));
    assert_eq!(BurstPeriod::new(3).span(), micros(300_000));
    assert_eq!(FtmsPerBurst::constant::<31>().exchanges(), 30);
    assert_eq!(FtmsPerBurst::constant::<1>().exchanges(), 0);
}

/// Every Burst Duration and Format And Bandwidth name has its standard code, and the code reads back
/// as the name.
///
/// SOURCE: IEEE Std 802.11-2024, 9.4.2.166 (Tables 9-322 and 9-325).
#[test]
fn the_codes_are_the_standards() {
    use FtmBurstDuration as D;
    use FtmFormatAndBandwidth as F;
    let durations = [
        (D::Micros250, 2, 250),
        (D::Micros500, 3, 500),
        (D::Millis1, 4, 1_000),
        (D::Millis2, 5, 2_000),
        (D::Millis4, 6, 4_000),
        (D::Millis8, 7, 8_000),
        (D::Millis16, 8, 16_000),
        (D::Millis32, 9, 32_000),
        (D::Millis64, 10, 64_000),
        (D::Millis128, 11, 128_000),
    ];
    for (duration, code, micros) in durations {
        assert_eq!(duration.wire().get(), code, "{duration:?}");
        assert_eq!(D::from_wire(code), Ok(duration));
        assert_eq!(duration.span::<()>(), DomainDuration::from_micros(micros));
    }
    let formats = [
        (F::NonHt5Mhz, 4),
        (F::NonHt10Mhz, 6),
        (F::NonHt20Mhz, 8),
        (F::HtMixed20Mhz, 9),
        (F::Vht20Mhz, 10),
        (F::HtMixed40Mhz, 11),
        (F::Vht40Mhz, 12),
        (F::Vht80Mhz, 13),
        (F::Vht80Plus80Mhz, 14),
        (F::Vht160MhzSeparateLos, 15),
        (F::Vht160MhzSingleLo, 16),
        (F::Dmg2160Mhz, 31),
    ];
    for (format, code) in formats {
        assert_eq!(format.wire().get(), code, "{format:?}");
        assert_eq!(F::from_wire(code), Ok(format));
    }
    let known = |codes: &[u8], code: u8| codes.contains(&code);
    let codes = durations.map(|(_, code, _)| code);
    for code in (0..16).filter(|code| !known(&codes, *code)) {
        assert_eq!(
            D::from_wire(code),
            Err(FtmParameterError::InvalidBurstDuration)
        );
    }
    let codes = formats.map(|(_, code)| code);
    for code in (0..64).filter(|code| !known(&codes, *code)) {
        assert_eq!(
            F::from_wire(code),
            Err(FtmParameterError::InvalidFormatAndBandwidth)
        );
    }
}
