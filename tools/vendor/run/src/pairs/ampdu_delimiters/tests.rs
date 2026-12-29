use super::*;
use crate::ours::Counting;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;

const fn case(rate: Rate, spacing: Spacing, psdu: u32) -> Case {
    Case {
        rate,
        spacing,
        psdu: PsduOctets::new(psdu),
    }
}

fn counted(octet: u8) -> Vec<Step> {
    counts(&[0, 0, 0, 0, octet, octet, 0, 0])
}

/// The expectation in figures: 32 octets of PSDU are a subframe of 36. The
/// vendor's 148 gives 28 delimiters at every rate; the standard's 13, 145
/// and 300 give none, 28 (27.25 rounded up) and 66.
#[test]
fn the_expectation_counts_the_rates_minimum_rounded_up() {
    let vendor = counted(28);
    for (rate, count) in [
        (Rate::Ht20Mcs0, 0),
        (Rate::Ht20Mcs7ShortGi, 28),
        (Rate::Ht40Mcs7ShortGi, 66),
    ] {
        assert_eq!(
            expected(case(rate, Spacing::Us16, 32), &vendor),
            counted(count),
            "{rate:?}"
        );
    }
    let past = case(Rate::Ht40Mcs7ShortGi, Spacing::Us16, 400);
    assert_eq!(expected(past, &counted(0)), counted(0));
}

/// Counts that are not the reading of the vendor's halfword are expected as
/// they are.
#[test]
fn an_unread_count_of_the_vendors_stays() {
    let at = case(Rate::Ht40Mcs7ShortGi, Spacing::Us16, 32);
    assert_eq!(expected(at, &counted(29)), counted(29));
}

/// Our side of every case is the expectation of the vendor's reading.
#[test]
fn ours_counts_what_is_expected_of_the_vendors_reading() {
    for case in CASES {
        let mut log = JournalLog::marked(models(case));
        let memories = RadioMemories::new(&mut log, 0);
        let counter = Counting::new(&log);
        let made = run_ours(case, &counter, &log, memories).expect("our side runs");
        let vendor = u32::from(case.spacing.vendor()).saturating_sub(subframe(case.psdu)) / 4;
        let vendor = counted(u8::try_from(vendor).expect("an octet"));
        assert_eq!(made.left, expected(case, &vendor), "{case:?}");
        assert_eq!(made.entries, 0, "a link writes no register");
    }
}
