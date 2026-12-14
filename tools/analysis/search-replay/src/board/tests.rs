use super::{codes, compare, render, render_codes};
use crate::compare::Start;
use crate::record::Scan;
use crate::synthetic::Bowl;
use crate::{Component, Measure, Reading, Search, Word, step};

/// A record of `passes` passes of one row, each the step scan over a
/// noisy bowl.
fn record(passes: u32) -> Vec<Scan> {
    struct Recording<'b> {
        bowl: &'b mut Bowl,
        points: [Vec<(u16, u16)>; 2],
    }
    impl Measure for Recording<'_> {
        fn measure(&mut self, component: Component, word: Word) -> u16 {
            let sar = self.bowl.measure(component, word);
            let [first, second] = &mut self.points;
            match component {
                Component::First => first.push((component.of(word), sar)),
                Component::Second => second.push((component.of(word), sar)),
            }
            sar
        }
    }
    (0..passes)
        .map(|pass| {
            let mut bowl = Bowl::noisy([259, 253], 4, Reading::new(2), u64::from(pass) + 3);
            let mut recording = Recording {
                bowl: &mut bowl,
                points: [Vec::new(), Vec::new()],
            };
            step::scan(&mut recording, [258, 254]);
            Scan {
                pass,
                row: 0,
                points: recording.points,
            }
        })
        .collect()
}

#[test]
fn a_record_of_the_step_scan_is_compared_with_every_search() {
    let scans = record(3);
    let board = compare(&scans, &[], 5).unwrap();
    assert_eq!((board.scans, board.passes), (3, 3));
    // The step scan over its own record, without the model: its
    // measurements are the record's.
    let step = board
        .rows
        .iter()
        .find(|row| row.search == Search::Step && row.start == Start::Cold)
        .unwrap();
    assert_eq!(step.measurements[1], board.recorded[1]);
    assert_eq!(step.modelled, 0);
    // A warm search has no run on the first pass: two passes' worth.
    let table = render(&board, Some(1500));
    assert!(table.contains("\nstep\tcold\t"), "{table}");
    assert!(table.contains("\ngolden 8\twarm\t"), "{table}");
}

#[test]
fn a_record_the_reference_does_not_replay_is_refused() {
    let mut scans = record(1);
    if let Some(scan) = scans.first_mut() {
        let [first, _] = &mut scan.points;
        first.reverse();
    }
    assert!(compare(&scans, &[], 1).is_err());
}

#[test]
fn each_scan_s_candidate_codes_are_the_reference_s_and_the_parabolas() {
    let scans = record(2);
    let found = codes(&scans).unwrap();
    assert_eq!(found.len(), 2);
    for (scan, codes) in scans.iter().zip(&found) {
        assert_eq!(codes.reference, crate::replay::check(scan).unwrap());
        assert_eq!(codes.start, [258, 254]);
        // The bowl's least is [259, 253]: each parabola lands within a code.
        for word in [codes.parabola_three, codes.parabola_five] {
            let [first, second] = word;
            assert!(
                first.abs_diff(259) <= 1 && second.abs_diff(253) <= 1,
                "{word:?}"
            );
        }
    }
    let table = render_codes(&found);
    assert!(
        table.starts_with("pass\trow\tstart\treference\tparabola 3\tparabola 5\n0\t0\t258,254\t"),
        "{table}"
    );
}
