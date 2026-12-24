//! The longest a procedure waits, as a table: how many times each of its waits.

use oer_portable_time_values::Duration;

/// The sum of `parts`, each a wait as many times as it is made. In a const item, so
/// that a sum past the range refuses to build.
pub(crate) const fn total<const N: usize>(parts: [(u64, Duration); N]) -> Duration {
    let mut sum = Duration::from_micros(0);
    let mut at = 0;
    while at < N {
        let (times, length) = parts[at];
        let Some(part) = length.checked_mul(times) else {
            panic!("a wait's repeats fit the range");
        };
        sum = match sum.checked_add(part) {
            Some(sum) => sum,
            None => panic!("a procedure's waits fit the range"),
        };
        at += 1;
    }
    sum
}
