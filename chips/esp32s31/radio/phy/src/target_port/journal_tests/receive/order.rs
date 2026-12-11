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

/// The estimate's settles: the start's enable, its 1 µs, the measurement's
/// enable; a hold after each sample that is not ready, none after the one
/// that is; the measurement's disable, its 1 µs, the start's disable.
#[test]
fn the_estimate_s_settles_lie_between_its_enables_and_after_each_sample_not_ready() {
    use crate::calibration::estimator::{ENABLE_SETTLE_MICROS, READINESS_HOLD_MICROS};
    let enable = Step::Settle(ENABLE_SETTLE_MICROS as u32);
    let hold = Step::Settle(READINESS_HOLD_MICROS as u32);
    for not_ready in [0, 1, 3] {
        let (result, steps) = steps_of(
            estimator(EstimatorReady::After(not_ready), 0),
            |counter, registers, record| {
                crate::calibration::estimator::dc_iq::<RomShortDelay, _>(
                    counter,
                    registers,
                    DC_IQ_REQUEST,
                    record,
                    WaitSite::RxDcOffset,
                )
            },
        );
        result.expect("the estimate ends");
        let steps: std::vec::Vec<Step> = steps
            .into_iter()
            .filter(|step| matches!(step, Step::Control(..) | Step::Ready | Step::Settle(_)))
            .collect();
        let mut expected = std::vec![
            Step::Control(false, false),
            Step::Control(false, false),
            Step::Control(true, false),
            enable,
            Step::Control(true, true),
        ];
        for _ in 0..not_ready {
            expected.extend([Step::Ready, hold]);
        }
        expected.extend([
            Step::Ready,
            Step::Control(true, false),
            enable,
            Step::Control(false, false),
        ]);
        assert_eq!(steps, expected, "{not_ready} reads not ready");
    }
}

/// Each round of the RX DC offset forces its two codes, waits out the
/// second's force test, settles 10 µs and then estimates: twelve rounds
/// over an offset outside every threshold. A code's bits above the test
/// value's nine land on the command's path, so the second code is known by
/// its selector.
#[test]
fn each_round_of_the_rx_dc_offset_settles_between_its_codes_and_its_estimate() {
    let settle = Step::Settle(crate::rx::dc_offset::RX_DCO_SETTLE_MICROS as u32);
    let (result, steps) = steps_of(
        EstimatorAnswers {
            dc: [0x3fff_0000, -0x3fff_0000, 0x7fff_ffff],
            ..estimator(EstimatorReady::After(0), 0)
        },
        |counter, registers, record| {
            crate::rx::dc_offset::rx_dco::<RomShortDelay, _>(
                counter,
                registers,
                [0x0100_0100; 2],
                record,
                WaitSite::RxDcOffset,
            )
        },
    );
    assert_eq!(result.map(|outcome| outcome.iterations), Ok(12));
    let starts = estimate_starts(&steps);
    assert_eq!(starts.len(), 12);
    let dco_b = at(Selector::DcoB, PbusPath::First, 0);
    for start in starts {
        let before = &steps[start - 3..start];
        assert!(
            matches!(
                before,
                [Step::Force(code), Step::Settle(_), last]
                    if code.selector == dco_b.selector && *last == settle
            ),
            "{before:?}"
        );
    }
}

/// The RX saturation settles 5 µs after its eleven force tests and before
/// its hundred samples of the activity indication.
#[test]
fn the_rx_saturation_settles_between_its_forces_and_its_samples() {
    let micros = crate::rx::saturation::PHY_RX_SATURATION_DELAY_MICROS;
    let (result, steps) = steps_of(
        estimator(EstimatorReady::Never, 7),
        |counter, registers, record| {
            crate::rx::saturation::rx_saturation::<RomShortDelay, _>(
                counter,
                registers,
                0,
                record,
                WaitSite::RxSaturation,
            )
        },
    );
    result.expect("the check ends");
    let steps: std::vec::Vec<Step> = steps
        .into_iter()
        .filter(|step| match step {
            Step::Force(_) | Step::Activity => true,
            Step::Settle(settle) => *settle == micros,
            _ => false,
        })
        .collect();
    let forces = steps
        .iter()
        .take_while(|step| matches!(step, Step::Force(_)))
        .count();
    assert_eq!(forces, 11);
    assert_eq!(steps[forces], Step::Settle(micros));
    assert_eq!(steps.len(), forces + 1 + 100);
    assert!(
        steps[forces + 1..]
            .iter()
            .all(|step| *step == Step::Activity)
    );
}

/// Each candidate of the crystal duty's search is written, its bus
/// command waited out, then settled 20 µs before its first measurement;
/// the initial and the restored duty's writes have no such settle.
#[test]
fn each_crystal_duty_candidate_settles_between_its_write_and_its_measurement() {
    use super::crystal_duty::{PARAMETER, Signal, answers};
    let duty = crate::analog::i2c::analog_i2c::ulp_bod::xtal_duty_candidate::ADDRESS;
    let settle = Step::Settle(crate::analog::crystal_duty::CANDIDATE_SETTLE_MICROS as u32);
    let (result, steps) = steps_of(
        answers(0x1e, EstimatorReady::After(0), Signal::Flat),
        |counter, registers, record| {
            crate::analog::crystal_duty::crystal_duty::<RomShortDelay, _>(
                counter,
                registers,
                PARAMETER,
                record,
                WaitSite::CrystalDuty,
            )
        },
    );
    result.expect("the calibration ends");
    let settled: std::vec::Vec<bool> = steps
        .iter()
        .enumerate()
        .filter(|(_, step)| {
            matches!(step, Step::Analog(command) if command.address == duty && command.written.is_some())
        })
        .map(|(index, _)| {
            matches!(
                steps.get(index + 1..index + 4),
                Some([Step::Settle(_), after, Step::Control(..)]) if *after == settle
            )
        })
        .collect();
    // Each pass: the initial duty, its 24 candidates, the restored duty.
    let mut pass = std::vec![false];
    pass.extend([true; 24]);
    pass.push(false);
    assert_eq!(settled, pass.repeat(2));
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
