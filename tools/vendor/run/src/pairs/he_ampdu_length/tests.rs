use super::*;
use crate::ours::Counting;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;

/// The vendor's thirty entries, MCS 0 to 9 of each guard interval.
///
/// SOURCE: `ROM_REV0_HE_MAX_APEP`.
const VENDOR: [u32; 30] = [
    3_700, 7_400, 11_100, 14_800, 22_500, 30_000, 33_600, 37_600, 45_000, 50_000, 3_500, 7_000,
    10_500, 14_000, 21_000, 28_200, 31_500, 35_200, 42_300, 47_000, 3_200, 6_400, 9_600, 12_800,
    19_000, 25_200, 28_700, 32_000, 37_800, 42_000,
];

/// Our side of every case is the expectation of the vendor's entry, longer
/// than it at each.
#[test]
fn ours_is_what_is_expected_of_each_entry() {
    for (case, entry) in CASES.into_iter().zip(VENDOR) {
        let mut log = JournalLog::marked(models(case));
        let memories = RadioMemories::new(&mut log, 0);
        let counter = Counting::new(&log);
        let made = run_ours(case, &counter, &log, memories).expect("our side runs");
        assert_eq!(
            made.left,
            expected(case, &[Step::Answer(entry)]),
            "{case:?}"
        );
        let [Step::Answer(ours)] = made.left[..] else {
            panic!("one answer")
        };
        assert!(ours > entry, "{case:?}: {ours}");
    }
}

/// The expectation in figures: MCS 0 at 0.8 us sends 14 octets and five
/// bits a symbol of 13.6 us, 398 symbols in the 5 418.8 us the preamble and
/// the extensions leave, so 5 818 octets with 22 bits of its own.
#[test]
fn the_expectation_fills_the_time_to_the_limit() {
    assert_eq!(
        expected(CASES[0], &[Step::Answer(3_700)]),
        [Step::Answer(5_818)]
    );
    // MCS 9's time holds more than the queue's length does.
    assert_eq!(
        expected(CASES[9], &[Step::Answer(50_000)]),
        [Step::Answer(65_535)]
    );
}

/// An answer that is not of the vendor's bound is expected as it is.
#[test]
fn an_answer_of_another_length_stays() {
    for octets in [0, 1_500, 5_000] {
        let vendor = [Step::Answer(octets)];
        assert_eq!(expected(CASES[0], &vendor), vendor);
    }
}
