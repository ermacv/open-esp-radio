use super::*;
use crate::ours::Counting;
use oer_soc_espressif_esp32s31_testing_models::radio::stand;

/// The vendor's answers to the twelve.
const VENDOR: [u32; 12] = [
    260, 260, 260, 260, 628, 632, 632, 632, 1_540, 1_540, 1_544, 1_544,
];

/// Our side of every case is the expectation of the vendor's answer, and is it where no padding is.
#[test]
fn ours_is_what_is_expected_of_each_answer() {
    for (case, answer) in CASES.into_iter().zip(VENDOR) {
        let log = JournalLog::marked(models(case));
        stand(&log, 0);
        let counter = Counting::new(&log);
        let made = run_ours(case, &counter, &log).expect("our side runs");
        let vendor = [Step::Answer(answer)];
        assert_eq!(made.left, expected(case, &vendor), "{case:?}");
        assert_eq!(
            made.left == vendor,
            case.psdu.get().is_multiple_of(4),
            "{case:?}"
        );
    }
}

/// An answer that counts something else is expected as it is.
#[test]
fn an_answer_of_another_reckoning_stays() {
    for answer in [0, 253, 257, 264] {
        let vendor = [Step::Answer(answer)];
        assert_eq!(expected(CASES[0], &vendor), vendor);
    }
}
