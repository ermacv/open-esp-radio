use super::*;

fn report(start: u16, bitmap: u64) -> BlockAckReport {
    BlockAckReport::new(SequenceNumber::new(start).unwrap(), bitmap)
}

fn sequence(value: u16) -> SequenceNumber {
    SequenceNumber::new(value).unwrap()
}

#[test]
fn the_bitmap_acknowledges_across_the_sequence_wrap() {
    let told = Told::of(report(0x0ffe, 0b1101), sequence(2));
    let delivered =
        [0x0ffe, 0x0fff, 0, 1, 2].map(|number| told.of_frame(sequence(number)) == Fate::Delivered);
    assert_eq!(delivered, [true, false, true, true, false]);
}

/// A recipient's scoreboard may begin past frames that it did not receive: nothing is told of them.
#[test]
fn a_number_before_the_start_is_not_told() {
    let told = Told::of(report(105, 0b1), sequence(106));
    let fates = [105, 106, 104, 41, 40].map(|number| told.of_frame(sequence(number)));
    let not = Fate::NotTold;
    assert_eq!(fates, [Fate::Delivered, Fate::Missed, not, not, not]);
}

/// The number behind the newest that went is the last at which a recipient's window may begin.
#[test]
fn a_window_that_begins_past_what_was_sent_tells_nothing_of_it() {
    let next = Told::of(report(101, 0), sequence(100));
    assert!(matches!(next, Told::OfThem(_)));
    assert_eq!(next.of_frame(sequence(100)), Fate::NotTold);
    let past = Told::of(report(102, u64::MAX), sequence(100));
    assert_eq!(past, Told::Past(sequence(102)));
    assert_eq!(
        [100, 102].map(|number| past.of_frame(sequence(number))),
        [Fate::Missed; 2]
    );
    // Over the end of the numbers.
    let over = Told::of(report(1, 0), sequence(0x0fff));
    assert_eq!(over, Told::Past(sequence(1)));
}

#[test]
fn early_bits_are_those_behind_the_newest_that_went() {
    let early = |start, bitmap, newest| {
        EarlyBits::of(report(start, bitmap), sequence(newest))
            .map(|early| (early.last.get(), early.count))
    };
    assert_eq!(early(100, 0b0111, 102), None);
    assert_eq!(early(100, 0b1111, 102), Some((103, 1)));
    // With a hole among them: the last says how far.
    assert_eq!(early(100, 0b10_1001, 100), Some((105, 2)));
    assert_eq!(early(101, 0b1, 100), Some((101, 1)));
    assert_eq!(early(100, 1 << 63, 162), Some((163, 1)));
    assert_eq!(early(100, 1 << 63, 163), None);
    // A report of long ago has none.
    assert_eq!(early(100, u64::MAX, 400), None);
    assert_eq!(early(0x0ffe, 0b1100, 0x0fff), Some((1, 2)));
}
