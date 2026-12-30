use std::thread;

use oer_board_host_link::test_support::Device;
use oer_build_image_report::memory::StackBound;

use super::*;
use crate::run::{self, Cause, Verdict};
use crate::tests::{SCENARIO, hello};
use crate::{Case, Failure, fakes};
use oer_protocols_hil_protocol::{GetUnservedLines, UnservedLines};

fn measured(bounds: &[(&str, u64, bool)]) -> Measurements {
    let mut measured = Measurements::default();
    for (name, bytes, complete) in bounds {
        measured.allocated_stacks.insert((*name).to_owned(), 16_384);
        measured.bounds.insert(
            (*name).to_owned(),
            StackBound {
                root: "main".to_owned(),
                bytes: *bytes,
                complete: *complete,
                holes: Default::default(),
                maximum_frame: 0,
            },
        );
    }
    measured
}

/// The image of one hart, its bounds proven.
fn proven() -> Measurements {
    measured(&[
        ("CPU0 task stack", 5_200, true),
        ("irq hart 0", 1_088, true),
    ])
}

/// [`verdicts`] of one case, no interrupt of whose device has no handler.
fn verdict(
    measured: &Measurements,
    task: Option<u32>,
    run: fn(&mut crate::Cx<'_>) -> Result<(), Failure>,
) -> (Verdict, serde_json::Value) {
    let bounds = Bounds::of(measured, &[ImageHart::plain(0)]);
    let (mut verdicts, told) = verdicts(
        bounds,
        task,
        [0; 2],
        &[Case {
            name: "case",
            within: Duration::from_secs(60),
            run,
        }],
    );
    (verdicts.remove(0), told)
}

/// Run `cases` over a device whose stacks went `task` and 1 088 octets deep, its image's as
/// `bounds`; `None`: it does not say. The lines `harts` raised an interrupt that nobody serves.
fn verdicts(
    bounds: Bounds,
    task: Option<u32>,
    harts: [u64; 2],
    cases: &[Case],
) -> (Vec<Verdict>, serde_json::Value) {
    let (mut device, link) = Device::new(7);
    let server = thread::spawn(move || {
        device.hello(hello());
        while let Some(request) = device.request() {
            match (request.decode(), task) {
                (Some(GetStackDepths), Some(task)) => {
                    let hart = HartStacks {
                        task,
                        interrupt: 1_088,
                    };
                    device.send(
                        request.request_id,
                        &StackDepths {
                            harts: [hart, HartStacks::default()],
                        },
                    );
                }
                (Some(GetStackDepths), None) => device.unanswered(),
                (None, _) if request.decode() == Some(GetUnservedLines) => {
                    device.send(request.request_id, &UnservedLines { harts });
                }
                (None, _) => crate::tests::answer_one(&mut device, &request),
            }
        }
    });
    let board = fakes::FakeBoard::new(Vec::new());
    let mut dut = [crate::tests::dut(link, &board).with_bounds(bounds)];
    let cases = cases.iter().collect::<Vec<_>>();
    let ran = run::cases(
        &mut dut,
        &SCENARIO,
        (&cases, None),
        &fakes::NO_EQUIPMENT,
        &mut Vec::new(),
        &mut Vec::new(),
    );
    drop(dut);
    server.join().expect("the device");
    let verdicts = ran
        .outcomes
        .iter()
        .map(|outcome| outcome.verdict.clone())
        .collect();
    let told = ran
        .measurements
        .iter()
        .find(|measured| measured.name.ends_with("/stacks"))
        .expect("what the stacks came to")
        .value
        .clone();
    (verdicts, told)
}

#[test]
fn a_stack_past_its_bound_fails_its_case_and_one_at_it_does_not() {
    assert_eq!(
        verdict(&proven(), Some(5_200), |_| Ok(())).0,
        Verdict::Passed
    );
    let (failed, told) = verdict(&proven(), Some(5_204), |_| Ok(()));
    let Verdict::Failed(reason) = failed else {
        panic!("{failed:?}");
    };
    assert!(
        reason.contains("hart 0's task stack went 5204 octets deep, past the 5200"),
        "{reason}"
    );
    assert_eq!(
        told,
        serde_json::json!([[
            {
                "task": { "deepest": 5_204, "bound": 5_200 },
                "interrupt": { "deepest": 1_088, "bound": 1_088 },
            },
            {},
        ]])
    );
}

/// The case's own reason stays beside the stack's.
#[test]
fn a_failed_case_names_its_reason_and_the_stack() {
    let failed = verdict(&proven(), Some(6_000), |_| {
        Err(Failure::Fail("its own".to_owned()))
    });
    let Verdict::Failed(reason) = failed.0 else {
        panic!("{failed:?}");
    };
    assert!(
        reason.starts_with("its own; ") && reason.contains("6000 octets"),
        "{reason}"
    );
}

/// A bound with holes, a size that is neither proven nor declared and a device that does not say are no success.
#[test]
fn what_was_not_compared_passes_no_case() {
    let open = measured(&[
        ("CPU0 task stack", 5_200, false),
        ("irq hart 0", 1_088, true),
    ]);
    let mut without = proven();
    without.bounds.remove("CPU0 task stack");
    for (measured, task) in [(open, Some(40)), (without, Some(40)), (proven(), None)] {
        let (verdict, _) = verdict(&measured, task, |_| Ok(()));
        let Verdict::NotJudged(Cause::Evidence, reason) = verdict else {
            panic!("{verdict:?}");
        };
        assert!(
            reason.starts_with("the stacks were not compared: "),
            "{reason}"
        );
    }
}

/// A stack whose size the image declares is compared with it where nothing is proven, and one written
/// to its last word may have gone deeper. A proof stands before a declaration.
#[test]
fn a_declared_size_is_what_an_unproven_stack_is_held_against() {
    let open = [
        ("CPU0 task stack", 5_200, false),
        ("irq hart 0", 1_088, true),
    ];
    let mut image = ImageHart::plain(0);
    image.stack.size = StackSize::Declared { bytes: 8_192 };
    let run = |measured: &[(&str, u64, bool)], task| {
        let bounds = Bounds::of(&crate::stacks::tests::measured(measured), &[image]);
        let case = Case {
            name: "case",
            within: Duration::from_secs(60),
            run: |_| Ok(()),
        };
        let (mut verdicts, told) = verdicts(bounds, Some(task), [0; 2], &[case]);
        (verdicts.remove(0), told[0][0]["task"].clone())
    };
    let (passed, told) = run(&open, 8_188);
    assert_eq!(passed, Verdict::Passed);
    assert_eq!(
        told,
        serde_json::json!({ "deepest": 8_188, "size": 8_192, "size_is": "declared, not proven" })
    );
    let (Verdict::Failed(reason), _) = run(&open, 8_192) else {
        panic!("a full stack passes");
    };
    assert!(
        reason.contains("8192 octets deep or deeper") && reason.contains("declares 8192"),
        "{reason}"
    );
    let proven = [
        ("CPU0 task stack", 5_200, true),
        ("irq hart 0", 1_088, true),
    ];
    assert!(matches!(run(&proven, 5_204).0, Verdict::Failed(_)));
}

/// A failure of the case is not hidden by what was not compared.
#[test]
fn a_failure_stays_one_where_nothing_was_compared() {
    let (verdict, _) = verdict(&proven(), None, |_| {
        Err(Failure::Fail("its own".to_owned()))
    });
    assert_eq!(verdict, Verdict::Failed("its own".to_owned()));
}

/// An interrupt without a handler fails the case that it was told in, whatever the case said, and none
/// behind it; one that a case raises itself fails none.
#[test]
fn an_interrupt_that_nobody_serves_fails_one_case() {
    let quiet = Case {
        name: "quiet",
        within: Duration::from_secs(60),
        run: |_| Ok(()),
    };
    let raises = Case {
        name: "raises",
        within: Duration::from_secs(60),
        run: |cx| cx.raises_unserved(1, 30),
    };
    let told = [1 << 5, 1 << 30];
    let bounds = Bounds::of(&proven(), &[ImageHart::plain(0)]);
    let (verdicts, _) = verdicts(bounds, Some(40), told, &[raises, quiet]);
    assert_eq!(
        verdicts,
        [
            Verdict::Failed("line 5 of hart 0 raised an interrupt that nobody serves".to_owned()),
            Verdict::Passed,
        ]
    );
}
