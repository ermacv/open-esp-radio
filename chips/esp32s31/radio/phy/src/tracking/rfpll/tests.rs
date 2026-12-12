use super::Request;

/// The correction is due when the temperature moved by the threshold or more
/// from the reference, warming or cooling, across the whole sensor range.
#[test]
fn a_correction_is_due_at_the_threshold_either_way() {
    let due = |current_temperature, reference_temperature, threshold_override| {
        Request {
            current_temperature,
            reference_temperature,
            current: crate::analog::rfpll::table_frequency!(1),
            threshold_override,
        }
        .is_due()
    };
    for (current, reference, threshold, expected) in [
        (35, 20, None, true),
        (5, 20, None, true),
        (34, 20, None, false),
        (6, 20, None, false),
        (20, 30, Some(10), true),
        (20, 31, Some(10), true),
        (21, 30, Some(10), false),
        (20, 20, Some(0), true),
        (i16::MIN, i16::MAX, Some(u8::MAX), true),
        (i16::MAX, i16::MIN, Some(u8::MAX), true),
    ] {
        assert_eq!(
            due(current, reference, threshold),
            expected,
            "{current} {reference} {threshold:?}"
        );
    }
}
