//! Where each settle of the receive leaves lies in its run's order, read
//! from the journal and the marks of its counter: every settle, hold and
//! poll asks its counter for its limit before its first sample, at its
//! place among the accesses.

use super::*;

/// The marks a run of `run` left among its steps, over `answers`.
fn steps_of<A: Answers, T>(
    answers: A,
    run: impl FnOnce(&Marking<'_>, &mut Hardware<'_, '_, A>, &mut PhyRecord) -> T,
) -> (T, std::vec::Vec<Step>) {
    let mut log = JournalLog::new(answers);
    let (result, _, marks) = on_marked(&mut log, run);
    (result, timeline(&log.accesses(), &marks))
}

/// The places where an estimate begins: the first write of its control
/// after a step that is not one, settles and the estimator's reads aside.
fn estimate_starts(steps: &[Step]) -> std::vec::Vec<usize> {
    let mut starts = std::vec::Vec::new();
    let mut last = None;
    for (index, step) in steps.iter().enumerate() {
        match step {
            Step::Settle(_) | Step::Ready | Step::Activity => continue,
            Step::Control(..) if !matches!(last, Some(Step::Control(..))) => starts.push(index),
            _ => {}
        }
        last = Some(*step);
    }
    starts
}

/// Each minimum of the RX gain's searches is settled 10 µs before its
/// first estimate, after the last force test of its round (its level, or a
/// radio round's codes) and that test's wait.
#[test]
fn each_rx_gain_minimum_settles_between_its_round_s_forces_and_its_estimate() {
    let settle = Step::Settle(crate::rx::gain::SEARCH_SETTLE_MICROS as u32);
    let mut tables = super::rx_gain::tables();
    let (result, steps) = steps_of(
        super::rx_gain::answers(EstimatorReady::After(0), super::rx_gain::NEAR),
        |counter, registers, record| {
            crate::rx::gain::rx_gain::<RomShortDelay, _, _, _>(
                counter,
                registers,
                &super::rx_gain::parameters(),
                &mut tables,
                record,
                |_, _| {},
            )
        },
    );
    result.expect("the procedure ends");
    let starts = estimate_starts(&steps);
    // A minimum of one estimate a search's measurement: two a baseband
    // round of the 19 gains, one a radio round of the 5 fine codes, each
    // search ending at its first round.
    assert_eq!(starts.len(), 19 * 2 + 5);
    for start in starts {
        let before = &steps[start - 3..start];
        assert!(
            matches!(before, [Step::Force(_), Step::Settle(_), last] if *last == settle),
            "{before:?}"
        );
    }
}
