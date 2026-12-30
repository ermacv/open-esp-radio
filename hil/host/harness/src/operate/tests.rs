//! An operation beside a case, over equipment that gives what it was told to.

use std::time::Duration;

use oer_board_host_link::test_support::Device;

use super::*;
use crate::{
    Case, Cx,
    fakes::{After, FakeEquipment},
};

const LIMIT: Duration = Duration::from_secs(5);

fn operation() -> Operation {
    Operation::Detect
}

fn output(bytes: &[u8]) -> Event {
    Event::Output(bytes.to_vec())
}

fn begin(equipment: &FakeEquipment) -> (Operating, Left) {
    start(equipment, ("case", time(equipment)), "ear", operation()).unwrap()
}

/// A minute of the equipment's own time.
fn time(equipment: &FakeEquipment) -> CaseTime {
    CaseTime::of(Duration::from_secs(60), &equipment.clock())
}

fn reason(failure: Failure) -> String {
    match failure {
        Failure::NotJudged(Cause::Stand, reason) => reason,
        other => panic!("the stand is at fault, not {other:?}"),
    }
}

#[test]
fn the_octets_are_in_the_file_while_the_case_goes_on() {
    let equipment = FakeEquipment::new(vec![(
        vec![output(b"head"), Event::Ready],
        After::Stopped(Ok(7)),
    )]);
    let (ear, left) = begin(&equipment);
    ear.ready(LIMIT).unwrap();
    assert_eq!(equipment.octets("case-ear"), b"head");
    assert_eq!(equipment.log(), ["start"]);
    let given = ear.end(LIMIT).unwrap();
    assert_eq!(
        given,
        Operated {
            file: "case-ear".into(),
            octets: 4,
            result: 7.into(),
        }
    );
    assert_eq!(
        left.settle().unwrap(),
        serde_json::json!({ "file": "case-ear", "octets": 4, "result": 7 })
    );
}

#[test]
fn an_operation_that_says_nothing_or_ends_first_is_not_ready() {
    for (after, expected) in [
        (After::Stopped(Ok(0)), "was not ready within 5s"),
        (After::Itself(Ok(0)), "ended before it was ready"),
        (After::Itself(Err("no radio")), "failed: no radio"),
    ] {
        let equipment = FakeEquipment::new(vec![(vec![output(b"x")], after)]);
        let (ear, _left) = begin(&equipment);
        let why = reason(ear.ready(LIMIT).unwrap_err());
        assert!(why.contains(expected), "{why}");
    }
}

/// One that ends by itself is waited for, and nobody stops it.
#[test]
fn an_operation_that_ends_by_itself_gives_what_it_gave() {
    for (after, expected) in [
        (After::Itself(Ok(7)), Ok(serde_json::json!(7))),
        (After::Itself(Err("no radio")), Err("failed: no radio")),
        (After::Stopped(Ok(7)), Err("did not end within")),
    ] {
        let equipment = FakeEquipment::new(vec![(vec![Event::Ready], after)]);
        let (operating, _left) = begin(&equipment);
        match (operating.finished(LIMIT), expected) {
            (Ok(given), Ok(result)) => assert_eq!(given.result, result),
            (Err(why), Err(expected)) => {
                let why = reason(why);
                assert!(why.contains(expected), "{why}");
            }
            (given, expected) => panic!("{given:?}, not {expected:?}"),
        }
    }
}

#[test]
fn octets_that_are_missing_stop_the_operation_and_fail_it() {
    let events = |lost| vec![Event::Ready, output(b"head"), lost, output(b"tail")];
    for (equipment, expected) in [
        (
            FakeEquipment::new(vec![(events(Event::Lost(9)), After::Stopped(Ok(7)))]),
            "9 octets were lost",
        ),
        (
            FakeEquipment::new(vec![(events(output(b"more")), After::Stopped(Ok(7)))]).with_room(6),
            "case-ear was not written: no space",
        ),
    ] {
        let (ear, left) = begin(&equipment);
        ear.ready(LIMIT).unwrap();
        // It ends without the case's word.
        let told = left.settle().unwrap();
        assert!(told["error"].as_str().unwrap().contains(expected), "{told}");
        assert_eq!(equipment.log(), ["start", "stop", "end"]);
        let why = reason(ear.end(LIMIT).unwrap_err());
        assert!(why.contains(expected), "{why}");
    }
}

/// Run `cases` on one device beside `equipment`.
fn run(equipment: &FakeEquipment, cases: &[&Case]) -> crate::run::Run {
    let (device, link) = Device::new(50);
    std::thread::spawn(move || crate::tests::serve(device));
    let board = crate::fakes::FakeBoard::new(Vec::new());
    let mut dut = [crate::tests::dut(link, &board)];
    let mut notes = Vec::new();
    crate::run::cases(
        &mut dut,
        &crate::tests::SCENARIO,
        (cases, None),
        equipment,
        &mut Vec::new(),
        &mut notes,
    )
}

/// A case that forgets its operation, by a failure as well.
fn leaves(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let ear = cx.operate("ear", operation())?;
    ear.ready(LIMIT)?;
    Err(Failure::Fail("the device answered wrong".to_owned()))
}

const LEAVES: Case = Case {
    name: "leaves",
    within: Duration::from_secs(60),
    run: leaves,
};
const AGAIN: Case = Case {
    name: "again",
    within: Duration::from_secs(60),
    run: leaves,
};

#[test]
fn what_a_case_left_running_ends_before_the_next_begins() {
    let one = || (vec![Event::Ready, output(b"heard")], After::Stopped(Ok(1)));
    let equipment = FakeEquipment::new(vec![one(), one()]);
    let run = run(&equipment, &[&LEAVES, &AGAIN]);
    assert_eq!(
        equipment.log(),
        ["start", "stop", "end", "start", "stop", "end"]
    );
    // The case's own verdict stands, and its file is named.
    let failed = crate::Verdict::Failed("the device answered wrong".to_owned());
    assert!(run.outcomes.iter().all(|outcome| outcome.verdict == failed));
    let kept = run
        .measurements
        .iter()
        .map(|kept| (kept.case, kept.name.as_str(), kept.value["file"].as_str()))
        .collect::<Vec<_>>();
    assert_eq!(
        kept,
        [
            ("leaves", "operation/ear", Some("leaves-ear")),
            ("again", "operation/ear", Some("again-ear")),
        ]
    );
}

#[test]
fn no_case_begins_beside_an_operation_that_does_not_end() {
    let equipment = FakeEquipment::new(vec![(vec![Event::Ready], After::Nothing)]);
    let run = run(&equipment, &[&LEAVES, &AGAIN]);
    let cases = run
        .outcomes
        .iter()
        .map(|outcome| outcome.case)
        .collect::<Vec<_>>();
    assert_eq!(cases, ["leaves", "again"]);
    assert!(matches!(
        run.outcomes[1].verdict,
        crate::Verdict::Skipped(_)
    ));
    let ended = run.ended.unwrap();
    assert_eq!(ended.cause, Cause::Stand);
    assert!(ended.reason.contains("runs still"), "{ended:?}");
}

/// A wait takes no longer than what is left of its case.
#[test]
fn an_operation_is_waited_for_no_longer_than_its_case_may_take() {
    let equipment = FakeEquipment::new(vec![(Vec::new(), After::Nothing)]);
    let time = CaseTime::of(Duration::from_secs(2), &equipment.clock());
    let (ear, _left) = start(&equipment, ("case", time), "ear", operation()).unwrap();
    let why = reason(ear.ready(LIMIT).unwrap_err());
    assert!(why.contains("was not ready within 2s"), "{why}");
}
