use super::*;

fn control(value: u16) -> SequenceControl {
    SequenceControl::from_bytes(value.to_le_bytes())
}

/// A retry of the last MPDU accepted is a duplicate; asking changes
/// nothing, so an MPDU refused after the question is no duplicate later.
#[test]
fn only_an_accepted_mpdu_makes_its_retry_a_duplicate() {
    let mut filter = RxDuplicateFilter::new();
    assert!(!filter.is_duplicate(RetrySubfield::Set, control(0x1230), None));
    assert!(!filter.is_duplicate(RetrySubfield::Set, control(0x1230), None));
    filter.accept(control(0x1230), None);
    assert!(filter.is_duplicate(RetrySubfield::Set, control(0x1230), None));
    assert!(!filter.is_duplicate(RetrySubfield::Clear, control(0x1230), None));
    assert!(!filter.is_duplicate(RetrySubfield::Set, control(0x1240), None));
    filter.accept(control(0x1240), None);
    assert!(!filter.is_duplicate(RetrySubfield::Set, control(0x1230), None));
}

/// Each sequence space is its own, and one with no MPDU yet knows none.
#[test]
fn a_space_knows_its_own_mpdus_alone() {
    let every = || (0..16).map(Tid::new).chain([None]);
    for tid in every() {
        let mut filter = RxDuplicateFilter::new();
        filter.accept(control(0), tid);
        for other in every() {
            assert_eq!(
                filter.is_duplicate(RetrySubfield::Set, control(0), other),
                other == tid
            );
        }
    }
}

/// Each four octets are one MPDU's Retry, Sequence Control and TID (none
/// when the fourth octet is no TID).
fn run_duplicate(count: usize) {
    let seed = [
        0, 0x30, 0x12, 0, 1, 0x30, 0x12, 0, 1, 0x30, 0x12, 0x80, 0, 0x40, 0x12, 17,
    ];
    oer_protocols_ieee80211_wire::fuzz::inputs(&[&seed], count, 128, |bytes| {
        let mut filter = RxDuplicateFilter::new();
        for &[retry, low, high, tid] in bytes.as_chunks::<4>().0 {
            let retry = if retry & 1 != 0 {
                RetrySubfield::Set
            } else {
                RetrySubfield::Clear
            };
            let sequence_control = SequenceControl::from_bytes([low, high]);
            let tid = (tid & 0x80 == 0).then_some(tid).and_then(Tid::new);
            if !filter.is_duplicate(retry, sequence_control, tid) {
                filter.accept(sequence_control, tid);
            }
            assert!(filter.is_duplicate(RetrySubfield::Set, sequence_control, tid));
        }
    });
}

#[test]
fn duplicate_filter_never_panics() {
    run_duplicate(oer_protocols_ieee80211_wire::fuzz::QUICK);
}

#[test]
#[ignore = "the full run"]
fn duplicate_filter_never_panics_full() {
    run_duplicate(oer_protocols_ieee80211_wire::fuzz::FULL);
}
