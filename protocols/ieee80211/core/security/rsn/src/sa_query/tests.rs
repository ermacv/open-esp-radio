use super::*;

/// The vendor's numbers.
const NUMBERS: SaQueryNumbers = SaQueryNumbers {
    retry: Duration::from_millis(200),
    timeout: Duration::from_millis(1_024),
};

fn transaction(octets: [u8; 2]) -> SaQueryTransaction {
    SaQueryTransaction::from_bytes(octets)
}

fn at(micros: u64) -> Instant {
    Instant::from_micros(micros)
}

fn begin(now: u64, random: u32) -> RunningSaQuery {
    RunningSaQuery::begin(at(now), random.to_le_bytes(), &NUMBERS).unwrap()
}

#[test]
fn a_matching_response_answers_the_procedure() {
    let query = begin(1_000, 65_525 + 7);
    assert_eq!(query.transaction(), transaction([7, 0]));
    assert_eq!(query.matches(transaction([6, 0])), SaQueryMatch::Another);
    assert_eq!(query.matches(transaction([8, 0])), SaQueryMatch::Another);
    assert_eq!(query.matches(transaction([7, 0])), SaQueryMatch::Answered);
}

#[test]
fn retries_every_200_ms_and_any_request_of_the_procedure_may_be_answered() {
    let mut query = begin(0, 100);
    assert_eq!(query.next_deadline(), at(200_000));
    assert_eq!(query.step(at(199_999), &NUMBERS), SaQueryStep::Wait);
    for (now, identifier) in [(200_000, 101), (400_000, 102)] {
        assert_eq!(
            query.step(at(now), &NUMBERS),
            SaQueryStep::Request(transaction([identifier, 0]))
        );
        assert_eq!(query.step(at(now), &NUMBERS), SaQueryStep::Wait);
    }
    for (identifier, expected) in [
        (99, SaQueryMatch::Another),
        (100, SaQueryMatch::Answered),
        (101, SaQueryMatch::Answered),
        (102, SaQueryMatch::Answered),
        (103, SaQueryMatch::Another),
    ] {
        assert_eq!(query.matches(transaction([identifier, 0])), expected);
    }
}

#[test]
fn no_response_within_1024_ms_times_out() {
    let mut query = begin(0, 0);
    for expected in 1..=5_u8 {
        assert_eq!(
            query.step(at(u64::from(expected) * 200_000), &NUMBERS),
            SaQueryStep::Request(transaction([expected, 0]))
        );
    }
    assert_eq!(query.next_deadline(), at(1_024_000));
    assert_eq!(query.step(at(1_023_999), &NUMBERS), SaQueryStep::Wait);
    assert_eq!(query.step(at(1_024_000), &NUMBERS), SaQueryStep::Unanswered);
}

/// A time in which nothing could go is none of the procedure's: both its times are later by as much, and
/// its Requests are the same.
#[test]
fn a_delay_moves_both_times_and_nothing_else() {
    let mut query = begin(0, 100);
    assert_eq!(
        query.step(at(200_000), &NUMBERS),
        SaQueryStep::Request(transaction([101, 0]))
    );
    let later = query.delayed(Duration::from_secs(3));
    assert_eq!(later.next_deadline(), at(3_400_000));
    assert_eq!(later.timeout(), at(4_024_000));
    assert_eq!(later.transaction(), query.transaction());
    assert_eq!(later.matches(transaction([100, 0])), SaQueryMatch::Answered);
}

/// However many Requests go, the time alone ends it, and each may still be answered.
#[test]
fn a_longer_time_has_more_requests_and_no_other_end() {
    let numbers = SaQueryNumbers {
        timeout: Duration::from_secs(60),
        ..NUMBERS
    };
    let mut query = RunningSaQuery::begin(at(0), [0; 4], &numbers).unwrap();
    for expected in 1..300_u16 {
        assert_eq!(
            query.step(at(u64::from(expected) * 200_000), &numbers),
            SaQueryStep::Request(transaction(expected.to_le_bytes()))
        );
    }
    assert_eq!(query.matches(transaction([44, 1])), SaQueryMatch::Another);
    for answered in [299_u16, 299 - 254] {
        let answered = query.matches(transaction(answered.to_le_bytes()));
        assert_eq!(answered, SaQueryMatch::Answered);
    }
    assert_eq!(
        query.step(at(60_000_000), &numbers),
        SaQueryStep::Unanswered
    );
}

#[test]
fn overflow_refuses_and_the_last_representable_window_finishes() {
    let boundary = u64::MAX - NUMBERS.timeout.as_micros();
    assert_eq!(
        RunningSaQuery::begin(at(boundary + 1), [9, 0, 0, 0], &NUMBERS),
        Err(SaQueryDeadlineOverflow)
    );
    let mut query = begin(boundary, 9);
    assert_eq!(query.transaction(), transaction([9, 0]));
    for ordinal in 1..=5_u8 {
        assert_eq!(
            query.step(at(boundary + u64::from(ordinal) * 200_000), &NUMBERS),
            SaQueryStep::Request(transaction([9 + ordinal, 0]))
        );
    }
    assert_eq!(query.next_deadline(), at(u64::MAX));
    assert_eq!(query.step(at(u64::MAX - 1), &NUMBERS), SaQueryStep::Wait);
    assert_eq!(query.step(at(u64::MAX), &NUMBERS), SaQueryStep::Unanswered);
}
