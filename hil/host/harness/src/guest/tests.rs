use std::time::Duration;

use crate::fakes::{CANCELS, FakeBoard, NO_EQUIPMENT};
use crate::finish::Board as _;
use crate::tests::{SCENARIO, answer, dut, hello};
use crate::{Case, Cause, Cx, Failure, Verdict, check, run};

const WITHIN: Duration = Duration::from_secs(5);
const READY: (&str, &str) = (
    "",
    "boot noise\n@READY protocol=4 app=x\n@ADDR 02:00:00:00:00:01\n",
);

/// What a guest says to a line that begins with a word.
type Says = &'static [(&'static str, &'static str)];
/// A case by its name.
type Named = (&'static str, fn(&mut Cx<'_>) -> Result<(), Failure>);

/// What `cases` came to on a board whose guest says `guest`, and how often each image was written for it.
fn run(guest: Says, cases: &[Named]) -> (Vec<Verdict>, (usize, usize)) {
    let mut board = FakeBoard::new(Vec::new());
    board.guest = guest;
    board.image_up.set(true);
    (board.hello, board.serve) = (hello, answer);
    let cases: Vec<Case> = cases
        .iter()
        .map(|(name, run)| Case {
            name,
            within: Duration::from_secs(60),
            run: *run,
        })
        .collect();
    let mut duts = [dut(board.connect().unwrap(), &board)];
    let ran = run::cases(
        &mut duts,
        &SCENARIO,
        (&cases.iter().collect::<Vec<_>>(), None),
        &NO_EQUIPMENT,
        &mut Vec::new(),
        &mut Vec::new(),
    );
    let verdicts = ran.outcomes.into_iter().map(|outcome| outcome.verdict);
    (verdicts.collect(), board.visits.get())
}

/// The device is on a boot of its own.
fn stands(cx: &mut Cx<'_>) -> Result<(), Failure> {
    check(cx.boot()?.boot_id == 101, "the boot behind the guest")
}

#[test]
fn a_guest_answers_and_the_device_is_a_new_boot_behind_it() {
    fn asks(cx: &mut Cx<'_>) -> Result<(), Failure> {
        let mut guest = cx.guest("dut", 4)?;
        let told = guest.ask("REPORT 1", WITHIN)?;
        check(
            told.len() == 2 && told[1].parsed::<u32>("lost") == Some(3),
            format!("{told:?}"),
        )?;
        guest.ends()?;
        stands(cx)
    }
    let says = &[
        READY,
        ("REPORT", "@RX lost=3\n@OK OTHER\nnoise\n@OK REPORT\n"),
    ];
    let (verdicts, visits) = run(says, &[("asks", asks), ("stands", stands)]);
    assert_eq!(verdicts, [Verdict::Passed, Verdict::Passed]);
    assert_eq!(visits, (1, 1));
}

#[test]
fn a_case_that_fails_beside_its_guest_leaves_the_board_with_its_own_image() {
    fn fails(cx: &mut Cx<'_>) -> Result<(), Failure> {
        let _guest = cx.guest("dut", 4)?;
        Err(Failure::Fail("the case".to_owned()))
    }
    let (verdicts, visits) = run(&[READY], &[("fails", fails), ("stands", stands)]);
    assert_eq!(
        verdicts,
        [Verdict::Failed("the case".to_owned()), Verdict::Passed]
    );
    assert_eq!(visits, (1, 1));
}

#[test]
fn a_refusal_names_the_command_and_none_of_its_other_words() {
    fn joins(cx: &mut Cx<'_>) -> Result<(), Failure> {
        cx.guest("dut", 4)?
            .ask("JOIN 13 name secret", WITHIN)
            .map(drop)
    }
    let says = &[READY, ("JOIN", "@ERR JOIN timeout\n")];
    let (verdicts, visits) = run(says, &[("joins", joins)]);
    let why = "the guest refused JOIN: timeout".to_owned();
    assert_eq!(verdicts, [Verdict::NotJudged(Cause::Stand, why)]);
    assert_eq!(visits, (1, 1));
}

#[test]
fn a_guest_that_is_not_ready_or_speaks_otherwise_goes_at_once() {
    fn asks(cx: &mut Cx<'_>) -> Result<(), Failure> {
        cx.guest("dut", 4).map(drop)
    }
    let (silent, visits) = run(&[], &[("asks", asks), ("stands", stands)]);
    let why = "the guest was not ready".to_owned();
    assert_eq!(
        silent,
        [Verdict::NotJudged(Cause::Link, why), Verdict::Passed]
    );
    assert_eq!(visits, (1, 1));
    let (another, visits) = run(&[("", "@READY protocol=3\n")], &[("asks", asks)]);
    let why = "the guest speaks protocol 3, not 4".to_owned();
    assert_eq!(another, [Verdict::Defect(why)]);
    assert_eq!(visits, (1, 1));
}

/// A case that asks its guest again and again is left at the next question once the run is cancelled, also where its guest
/// would answer, and the board has its own image again.
#[test]
fn a_case_that_asks_on_ends_with_the_run() {
    fn asks_on(cx: &mut Cx<'_>) -> Result<(), Failure> {
        let mut guest = cx.guest("dut", 4)?;
        for asked in 0..100 {
            let left = guest.ask(if asked == 3 { CANCELS } else { "LEVEL" }, WITHIN);
            check(left.is_ok() == (asked < 3), format!("{asked}: {left:?}"))?;
            if asked == 4 {
                return left.map(drop);
            }
        }
        Ok(())
    }
    let says = &[
        READY,
        ("LEVEL", "@LEVEL rssi=-60\n@OK LEVEL\n"),
        (CANCELS, "@OK CANCELS\n"),
    ];
    let (verdicts, visits) = run(says, &[("asks-on", asks_on)]);
    let why = "the guest was left: the run is cancelled".to_owned();
    assert_eq!(verdicts, [Verdict::NotJudged(Cause::Cancelled, why)]);
    assert_eq!(visits, (1, 1));
}
