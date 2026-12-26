use super::*;

#[test]
fn dot11g_54m_record_has_the_vendor_retry_ladder() {
    let schedule = record(RateScheduleKind::Dot11G, 0);
    assert_eq!(schedule_publication_limit(schedule), 32);
    assert_eq!(
        schedule_rate_after_failures(schedule, 0),
        Some(RateCode::new(0x0c))
    );
    assert_eq!(
        schedule_rate_after_failures(schedule, 1),
        Some(RateCode::new(0x0c))
    );
    assert_eq!(
        schedule_rate_after_failures(schedule, 2),
        Some(RateCode::new(0x08))
    );
    assert_eq!(
        schedule_rate_after_failures(schedule, 3),
        Some(RateCode::new(0x08))
    );
    assert_eq!(
        schedule_rate_after_failures(schedule, 4),
        Some(RateCode::new(0x0b))
    );
    assert_eq!(
        schedule_rate_after_failures(schedule, 6),
        Some(RateCode::new(0x0b))
    );
    assert_eq!(
        schedule_rate_after_failures(schedule, 7),
        Some(RateCode::new(0x06))
    );
    assert_eq!(
        schedule_rate_after_failures(schedule, 31),
        Some(RateCode::new(0x06))
    );
    assert_eq!(schedule_rate_after_failures(schedule, 32), None);
}

#[test]
fn post_attach_indices_are_materialized_in_every_arena() {
    let mut total = 0;
    for kind in RATE_SCHEDULE_KINDS {
        for index in 0..crate::rate_schedule::record_count(kind) {
            let schedule = record(kind, index as u8);
            assert_eq!(schedule_state(schedule).index.get(), index);
            total += 1;
        }
    }
    assert_eq!(total, 71);
}

#[test]
fn recovered_boundary_records_match_the_pinned_tables() {
    assert_eq!(
        schedule_state(record(RateScheduleKind::Dot11Ax, 0)),
        RateScheduleRecordState {
            rate: RateCode::new(0x23),
            retry_limit: 2,
            threshold: SuccessShare::of_parts(0x72),
            index: RecordIndex::constant::<0>(),
        }
    );
    assert_eq!(
        schedule_state(record(RateScheduleKind::Dot11N, 13)),
        RateScheduleRecordState {
            rate: RateCode::new(0x29),
            retry_limit: 2,
            threshold: SuccessShare::NONE,
            index: RecordIndex::constant::<13>(),
        }
    );
    assert!(rate_schedule(RateScheduleKind::Lora, RecordIndex::constant::<2>()).is_none());
}

#[test]
fn legacy_codes_locate_their_dot11g_records() {
    // 54 Mb/s (code 0x0c) is record zero; 1 Mb/s (code 0x00) record ten.
    assert_eq!(
        dot11g_schedule_for_legacy_rate(RateCode::new(0x0c)),
        Some(record(RateScheduleKind::Dot11G, 0))
    );
    assert_eq!(
        dot11g_schedule_for_legacy_rate(RateCode::new(0x00)),
        Some(record(RateScheduleKind::Dot11G, 10))
    );
    assert_eq!(dot11g_schedule_for_legacy_rate(RateCode::new(0x10)), None);
    assert_eq!(
        rate_to_schedule_index(RateIndexMap::Lora, RateCode::new(0x2a)),
        Some(RecordIndex::constant::<0>())
    );
}

#[test]
fn every_mapped_code_resolves_inside_its_family_arena() {
    for (map, kind) in [
        (RateIndexMap::Dot11B, RateScheduleKind::Dot11B),
        (RateIndexMap::Dot11G, RateScheduleKind::Dot11G),
        (RateIndexMap::Dot11N, RateScheduleKind::Dot11N),
        (RateIndexMap::Dot11Ax, RateScheduleKind::Dot11Ax),
        (RateIndexMap::Lora, RateScheduleKind::Lora),
    ] {
        for code in (0..=u8::MAX).map(RateCode::new) {
            if let Some(index) = rate_to_schedule_index(map, code) {
                assert!(
                    crate::rate_schedule::rate_schedule(kind, index).is_some(),
                    "{map:?} rate {code:?} has no record {index:?}"
                );
            }
        }
    }
}

#[test]
fn arithmetic_rate_maps_refuse_underflow_and_out_of_arena_positions() {
    for (map, last_subtracted) in [(RateIndexMap::Dot11N, 24), (RateIndexMap::Dot11Ax, 26)] {
        let index = |code| rate_to_schedule_index(map, RateCode::new(code)).map(RecordIndex::to_u8);
        assert_eq!(index(last_subtracted), Some(0));
        assert_eq!(index(last_subtracted + 1), None);
        assert_eq!(index(3), None);
        assert_eq!(index(4), None);
        assert_eq!(index(u8::MAX), None);
    }
}

#[test]
fn no_record_grants_more_publications_than_the_largest_budget() {
    let mut largest_seen = false;
    for kind in RATE_SCHEDULE_KINDS {
        for index in 0..record_count(kind) {
            let schedule = record(kind, u8::try_from(index).unwrap());
            let limit = schedule_publication_limit(schedule);
            assert!(limit <= MAX_SCHEDULE_PUBLICATION_LIMIT);
            largest_seen |= limit == MAX_SCHEDULE_PUBLICATION_LIMIT;
        }
    }
    assert!(largest_seen, "the bound is a record's own budget");
}
