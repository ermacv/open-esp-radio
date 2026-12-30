use std::{thread, time::Duration};

/// The build of a test's image: the package's defaults.
fn defaults() -> oer_build_image_bundle::BuildChoice {
    oer_build_image_bundle::BuildChoice {
        features: Vec::new(),
        default_features: true,
        instrumentation: Vec::new(),
    }
}

use oer_board_host_link::test_support::{Device, HELLO};
use oer_build_image_build::images::WhenBroken;
use oer_hil_services_profile::sampler;
use oer_protocols_hil_protocol::{BootEvidence, End, GetBootStatus, ResetReason, Stood};
use oer_protocols_host_link_wire::{
    Hello, Key, Message, RejectReason,
    base::{GetImageKeys, ImageKeyPage, KeysSaid, digest, sorted_keys},
};
use serde::{Deserialize, Serialize};

use crate::dut::RECONNECT;
use crate::fakes::NO_EQUIPMENT;
use crate::{Case, Cause, Cleanup, Cx, Ended, Failure, Outcome, Scenario, Verdict, check, run};

/// The timeout of a case's request: virtual, the link's clock moves only
/// when its device lets a request go unanswered.
const TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, postcard_schema::Schema)]
struct Ask(u8);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, postcard_schema::Schema)]
struct Told(u8);

oer_protocols_host_link_wire::messages! {
    endpoint Ask = "test/ask" => Told;
    topic Told = "test/told";
}

const SERVICE: &[Key] = &[Ask::KEY, Told::KEY];
pub(crate) const SCENARIO: Scenario = Scenario::new("test", "test-image", &[SERVICE]);

/// Run `cases` on the device behind `link`.
fn run_cases(link: oer_board_host_link::Link, cases: &[&Case]) -> run::Run {
    let board = crate::fakes::FakeBoard::new(Vec::new());
    let mut dut = [crate::dut::Dut::new(
        Some(link),
        &board,
        IMAGE,
        defaults(),
        RECONNECT,
    )];
    run::cases(
        &mut dut,
        &SCENARIO,
        (cases, None),
        &NO_EQUIPMENT,
        &mut Vec::new(),
        &mut Vec::new(),
    )
}

/// The device behind `link` of `board`, which runs the tests' image.
pub(crate) fn dut<'a>(
    link: oer_board_host_link::Link,
    board: &'a crate::fakes::FakeBoard,
) -> crate::dut::Dut<'a> {
    crate::dut::Dut::new(Some(link), board, IMAGE, defaults(), RECONNECT)
}

/// The identity of the image the tests built.
const IMAGE: u32 = 0x5eed_0001;

/// The image's capability set: the service's keys, ascending.
const SERVED: [Key; 2] = sorted_keys([Ask::KEY, Told::KEY]);

/// The Hello of the built image, which serves the test service.
pub(crate) fn hello() -> Hello {
    Hello {
        image: IMAGE,
        keys: KeysSaid {
            count: SERVED.len() as u16,
            digest: digest(&SERVED),
        },
        ..HELLO
    }
}

/// Say Hello and [`answer`].
pub(crate) fn serve(mut device: Device) {
    device.hello(hello());
    answer(device);
}

/// Serve the image's key pages, then answer `Ask(n)` with `Told(n + 1)`,
/// refuse `Ask(0)`, leave `Ask(1)` and any other request unanswered and
/// reboot on `Ask(2)`. Before
/// its answer, `Ask(UNASKED)` sends a message nobody asked for, `Ask(GAP)`
/// skips two numbers of its sequence, `Ask(TORN)` writes a torn frame and
/// `Ask(NOTE)` a line of text.
pub(crate) fn answer(mut device: Device) {
    while let Some(request) = device.request() {
        answer_one(&mut device, &request);
    }
}

/// One request of [`answer`].
pub(crate) fn answer_one(
    device: &mut Device,
    request: &oer_board_host_link::test_support::Request,
) {
    if let Some(GetImageKeys { first }) = request.decode() {
        let keys = SERVED
            .iter()
            .copied()
            .skip(usize::from(first))
            .take(1)
            .collect();
        device.send(
            request.request_id,
            &ImageKeyPage {
                first,
                total: SERVED.len() as u16,
                keys,
            },
        );
    } else if let Some(GetBootStatus) = request.decode() {
        device.send(
            request.request_id,
            &BootEvidence {
                reset_reason: ResetReason::Software,
                raw_reset_reason: 12,
                raw_reset_reason_hart1: 0,
                stood: [Stood::At(0x4200_0044), Stood::Held],
                end: End::Unrecorded,
                starts: 1,
            },
        );
    } else if let Some(Ask(value)) = request.decode() {
        match value {
            0 => device.refuse(request.request_id, RejectReason::Busy),
            1 => device.unanswered(),
            2 => device.reboot(device.boot_id + 1, hello()),
            _ => {
                match value {
                    UNASKED => device.unasked(),
                    GAP => device.sequence += 2,
                    TORN => device.write(&[0, 0x05, 1, 2, 0]),
                    NOTE => device.write(b"\nwritten before the reset\n"),
                    _ => {}
                }
                device.send(request.request_id, &Told(value + 1));
            }
        }
    } else {
        device.unanswered();
    }
}

/// The requests whose answer follows a fault of the line ([`serve`]).
const UNASKED: u8 = 100;
const GAP: u8 = 101;
const TORN: u8 = 102;
const NOTE: u8 = 103;

fn ask(value: u8) -> impl Fn(&mut Cx<'_>) -> Result<(), Failure> {
    move |cx| {
        let Told(answer) = cx.call(Ask(value), TIMEOUT)?;
        check(answer == value + 1, "the answer is one more")
    }
}

fn verdicts(outcomes: &[Outcome]) -> Vec<(&'static str, u8)> {
    outcomes
        .iter()
        .map(|outcome| (outcome.case, outcome.verdict.exit_code()))
        .collect()
}

#[test]
fn cases_pass_fail_and_a_reboot_fails_its_case_but_not_the_next() {
    let (device, link) = Device::new(10);
    let server = thread::spawn(move || serve(device));
    let cases = [
        Case {
            name: "answers",
            within: Duration::from_secs(60),
            run: |cx| ask(7)(cx),
        },
        Case {
            name: "refused",
            within: Duration::from_secs(60),
            run: |cx| ask(0)(cx),
        },
        Case {
            name: "reboots",
            within: Duration::from_secs(60),
            run: |cx| ask(2)(cx),
        },
        Case {
            name: "after-reboot",
            within: Duration::from_secs(60),
            run: |cx| {
                check(cx.boot()?.boot_id == 11, "the case runs on the new boot")?;
                ask(9)(cx)
            },
        },
    ];
    let selected = cases.iter().collect::<Vec<_>>();
    let run = run_cases(link, &selected);
    let outcomes = &run.outcomes;
    assert_eq!(
        verdicts(outcomes),
        [
            ("answers", 0),
            ("refused", 1),
            ("reboots", 1),
            ("after-reboot", 0)
        ],
        "{outcomes:?}"
    );
    server.join().unwrap();
}

#[test]
fn a_reboot_prints_how_the_previous_boot_ended() {
    let images = [oer_board_host_link::Functions {
        label: "runtime",
        instructions: None,
        functions: vec![oer_board_host_link::Function {
            start: oer_portable_values_address_space::Address::new(0x4200_0040),
            size: oer_portable_values_address_space::Offset::new(0x40),
            name: String::from("app::wait"),
        }],
    }];
    let (device, link) = Device::new(10);
    let server = thread::spawn(move || serve(device));
    let cases = [Case {
        name: "reboots",
        within: Duration::from_secs(60),
        run: |cx| ask(2)(cx),
    }];
    let selected = cases.iter().collect::<Vec<_>>();
    let board = crate::fakes::FakeBoard::new(Vec::new());
    let mut dut = [
        crate::dut::Dut::new(Some(link), &board, IMAGE, defaults(), RECONNECT).with_images(&images),
    ];
    let mut out = Vec::new();
    run::cases(
        &mut dut,
        &SCENARIO,
        (&selected, None),
        &NO_EQUIPMENT,
        &mut out,
        &mut Vec::new(),
    );
    let out = String::from_utf8(out).unwrap();
    assert!(
        out.contains("boot 000000000000000b: the previous boot ended with reset Software (raw 12), Unrecorded, the harts [At(42000044), Held]; starts in a row: 1\n  hart 0 stood at 0x42000044: runtime app::wait+0x4\n"),
        "{out}"
    );
    drop(dut);
    server.join().unwrap();
}

#[test]
fn an_unconfirmed_request_skips_the_rest_of_its_boot() {
    let (device, link) = Device::new(20);
    let server = thread::spawn(move || serve(device));
    let cases = [
        Case {
            name: "silent",
            within: Duration::from_secs(60),
            run: |cx| ask(1)(cx),
        },
        Case {
            name: "next",
            within: Duration::from_secs(60),
            run: |cx| ask(7)(cx),
        },
    ];
    let selected = cases.iter().collect::<Vec<_>>();
    let run = run_cases(link, &selected);
    let outcomes = &run.outcomes;
    assert_eq!(
        verdicts(outcomes),
        [("silent", 2), ("next", 2)],
        "{outcomes:?}"
    );
    assert!(matches!(
        &outcomes[0].verdict,
        Verdict::NotJudged(Cause::Link, _)
    ));
    // It never began.
    assert!(matches!(&outcomes[1].verdict, Verdict::Skipped(_)));
    assert_eq!((outcomes[0].took.is_some(), outcomes[1].took), (true, None));
    server.join().unwrap();
}

#[test]
fn a_console_that_answers_is_told_from_a_silent_one_after_a_lost_response() {
    use crate::fakes::{Behavior, device};
    use crate::run::print_link_probe;
    use oer_protocols_host_link_wire::base::{GetLinkHealth, LinkHealth};

    let probe = |link: &oer_board_host_link::Link| {
        let boot = link.boot(TIMEOUT).unwrap();
        let mut out = Vec::new();
        print_link_probe(link, &boot, 25, TIMEOUT, &mut out);
        String::from_utf8(out).unwrap()
    };

    let silent = device(1, Behavior::Mute);
    let line = probe(&silent);
    assert!(
        line.starts_with("request 25: the console does not answer"),
        "{line}"
    );

    let (mut answering, link) = Device::new(2);
    answering.hello(hello());
    let server = thread::spawn(move || {
        while let Some(request) = answering.request() {
            if request.decode::<GetLinkHealth>().is_some() {
                answering.send(
                    request.request_id,
                    &LinkHealth {
                        rx_frames: 9,
                        rx_torn: 0,
                        rx_corrupt: 0,
                        rx_overlong: 0,
                        rx_undecoded: 0,
                        tx_frames: 0,
                        tx_dropped: 0,
                    },
                );
            } else {
                answering.unanswered();
            }
        }
    });
    let line = probe(&link);
    assert!(
        line.starts_with("request 25: the console answers after") && line.contains("rx_frames: 9"),
        "{line}"
    );
    drop(link);
    server.join().unwrap();
}

#[test]
fn another_image_than_the_built_one_runs_no_case() {
    let (mut device, link) = Device::new(40);
    let server = thread::spawn(move || {
        device.hello(Hello {
            image: IMAGE + 1,
            ..hello()
        });
        while device.request().is_some() {
            device.unanswered();
        }
    });
    let cases = [Case {
        name: "answers",
        within: Duration::from_secs(60),
        run: |cx| ask(7)(cx),
    }];
    let selected = cases.iter().collect::<Vec<_>>();
    let run = run_cases(link, &selected);
    let outcomes = &run.outcomes;
    assert!(matches!(&outcomes[..], [one] if matches!(one.verdict, Verdict::Skipped(_))));
    let Some(Ended {
        cause: Cause::Link,
        reason,
    }) = &run.ended
    else {
        panic!("{:?}", run.ended);
    };
    assert!(
        reason.contains("5eed0002") && reason.contains("5eed0001"),
        "{reason}"
    );
    server.join().unwrap();
}

#[test]
fn an_image_without_the_scenarios_service_runs_no_case() {
    let (mut device, link) = Device::new(30);
    let server = thread::spawn(move || {
        device.hello(Hello {
            image: IMAGE,
            keys: KeysSaid {
                count: 0,
                digest: digest(&[]),
            },
            ..HELLO
        });
        while device.request().is_some() {
            device.unanswered();
        }
    });
    let cases = [Case {
        name: "answers",
        within: Duration::from_secs(60),
        run: |cx| ask(7)(cx),
    }];
    let selected = cases.iter().collect::<Vec<_>>();
    let run = run_cases(link, &selected);
    let outcomes = &run.outcomes;
    assert_eq!(verdicts(outcomes), [("answers", 2)], "{outcomes:?}");
    let reason = &run.ended.as_ref().unwrap().reason;
    assert!(reason.contains(&Ask::KEY.to_string()), "{reason}");
    server.join().unwrap();
}

#[test]
fn key_pages_other_than_the_announced_set_run_no_case() {
    let page = |first: u16, keys: &[Key]| ImageKeyPage {
        first,
        total: 2,
        keys: keys.iter().copied().collect(),
    };
    let [low, high] = SERVED;
    let wrong_digest = Hello {
        keys: KeysSaid {
            digest: digest(&SERVED) ^ 1,
            ..hello().keys
        },
        ..hello()
    };
    let three = Hello {
        keys: KeysSaid {
            count: 3,
            ..hello().keys
        },
        ..hello()
    };
    let three_page = |first: u16, keys: &[Key]| ImageKeyPage {
        total: 3,
        ..page(first, keys)
    };
    for (what, hello, pages) in [
        ("wrong digest", wrong_digest, vec![page(0, &SERVED)]),
        (
            "repeated key",
            hello(),
            vec![page(0, &[low]), page(1, &[low])],
        ),
        ("permuted keys", hello(), vec![page(0, &[high, low])]),
        (
            "last page too long",
            hello(),
            vec![page(0, &[low]), page(1, &[high, Key([0xff; 8])])],
        ),
        (
            "empty page before the end",
            three,
            vec![
                three_page(0, &[low]),
                three_page(1, &[]),
                three_page(1, &[high]),
            ],
        ),
    ] {
        let (mut device, link) = Device::new(50);
        let server = thread::spawn(move || {
            device.hello(hello);
            let mut pages = pages.into_iter();
            let mut asked = false;
            while let Some(request) = device.request() {
                if request.decode::<GetImageKeys>().is_some() {
                    match pages.next() {
                        Some(page) => device.send(request.request_id, &page),
                        None => device.unanswered(),
                    }
                } else {
                    asked = true;
                    device.unanswered();
                }
            }
            asked
        });
        let cases = [Case {
            name: "answers",
            within: Duration::from_secs(60),
            run: |cx| ask(7)(cx),
        }];
        let selected = cases.iter().collect::<Vec<_>>();
        let run = run_cases(link, &selected);
        let outcomes = &run.outcomes;
        assert_eq!(verdicts(outcomes), [("answers", 2)], "{what}: {outcomes:?}");
        assert!(run.ended.is_some(), "{what}");
        assert!(!server.join().unwrap(), "{what}: a case ran");
    }
}

fn outcome(case: &'static str, verdict: Verdict) -> Outcome {
    Outcome {
        case,
        verdict,
        took: None,
        within: Duration::from_secs(60),
    }
}

/// What outranks what in a run, and its exit code: a failure, the scenario's own mistake, what was not judged and what
/// never began. Only a run whose every case passed is a pass.
#[test]
fn the_worst_case_is_the_run_s_and_a_case_that_never_began_is_no_pass() {
    let failed = Verdict::Failed("wrong".into());
    let defect = Verdict::Defect("no role".into());
    let unjudged = Verdict::NotJudged(Cause::Link, "link".into());
    let skipped = Verdict::Skipped("no time".into());
    let of = |verdicts: &[&Verdict]| {
        let outcomes = verdicts
            .iter()
            .map(|verdict| outcome("a", (*verdict).clone()))
            .collect::<Vec<_>>();
        let mut out = Vec::new();
        let clean = Some(&Cleanup::Clean);
        let verdict = run::summary(&SCENARIO, NONE, (&outcomes, None), clean, &mut out);
        (verdict, String::from_utf8(out).unwrap())
    };
    let passed = Verdict::Passed;
    for (verdicts, worst, code) in [
        (&[&passed, &passed][..], &passed, 0),
        (&[&skipped, &passed], &skipped, 2),
        (&[&skipped, &unjudged, &passed], &unjudged, 2),
        (&[&defect, &unjudged, &skipped], &defect, 3),
        (&[&defect, &failed, &unjudged], &failed, 1),
    ] {
        let (verdict, _) = of(verdicts);
        assert_eq!((&verdict, verdict.exit_code()), (worst, code));
    }
    let (_, text) = of(&[&unjudged, &failed, &passed, &skipped]);
    assert_eq!(
        text,
        "cleanup: clean\nscenario test: 1 passed, 1 failed, 1 not judged, 1 skipped\n"
    );
    let none = |ended| run::summary(&SCENARIO, NONE, (&[], ended), None, &mut Vec::new());
    assert_eq!(none(None).exit_code(), 2, "no case ran");
    // What ended the run early keeps it from a pass whatever its cases said.
    let ended = Ended::by(Cause::Cancelled, "a signal");
    let verdict = run::summary(
        &SCENARIO,
        NONE,
        (&[outcome("a", Verdict::Passed)], Some(&ended)),
        None,
        &mut Vec::new(),
    );
    assert!(matches!(verdict, Verdict::NotJudged(Cause::Cancelled, _)));
}

/// Past its limit a case is not judged, whatever it says, but for a failure; and a wait of it ends with it. Its next
/// one asks the device for nothing.
#[test]
fn a_case_ends_with_its_time_and_a_run_begins_none_that_does_not_fit() {
    use crate::fakes::{TICK, Ticking};
    let (device, link) = Device::new(10);
    let server = thread::spawn(move || serve(device));
    let case = |name, ticks: u32, run| Case {
        name,
        within: TICK * ticks,
        run,
    };
    let cases = [
        case("late", 1, |_| Ok(())),
        case("late-and-wrong", 1, |_| check(false, "it is wrong")),
        case("asks-for-good", 9, |cx| {
            loop {
                ask(7)(cx)?;
            }
        }),
        case("in-time", 100, |cx| ask(7)(cx)),
        case("does-not-fit", 2_000, |_| Ok(())),
    ];
    let selected = cases.iter().collect::<Vec<_>>();
    let board = crate::fakes::FakeBoard::new(Vec::new());
    let mut dut = [dut(link, &board)];
    let run = run::cases(
        &mut dut,
        &SCENARIO,
        (&selected, Some(TICK * 1_000)),
        &Ticking::default(),
        &mut Vec::new(),
        &mut Vec::new(),
    );
    drop(dut);
    server.join().unwrap();
    let said = run
        .outcomes
        .iter()
        .map(|outcome| {
            (
                outcome.case,
                outcome.verdict.word(),
                outcome.verdict.cause(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        said,
        [
            ("late", "not-judged", Some(Cause::Time)),
            ("late-and-wrong", "failed", None),
            ("asks-for-good", "not-judged", Some(Cause::Time)),
            ("in-time", "passed", None),
            ("does-not-fit", "skipped", None),
        ],
        "{:?}",
        run.outcomes
    );
    assert_eq!(run.ended, None, "a skipped case ends no run");
}

/// A case that panics is the scenario's mistake, and the next one runs.
#[test]
fn a_case_that_panics_is_a_defect_of_the_scenario() {
    let (device, link) = Device::new(10);
    let server = thread::spawn(move || serve(device));
    let cases = [
        Case {
            name: "panics",
            within: Duration::from_secs(60),
            run: |_| panic!("the scenario's own"),
        },
        Case {
            name: "next",
            within: Duration::from_secs(60),
            run: |cx| ask(7)(cx),
        },
    ];
    let run = run_cases(link, &cases.iter().collect::<Vec<_>>());
    assert_eq!(verdicts(&run.outcomes), [("panics", 3), ("next", 0)]);
    server.join().unwrap();
}

/// No device: nothing was built.
const NONE: (&[run::Ran], WhenBroken) = (&[], WhenBroken::Refused);

fn broken(check: &str) -> run::Broken {
    run::Broken {
        check: check.to_owned(),
        found: "failed: too large".to_owned(),
    }
}

/// The last line says the flag that let an image run and what the image broke. The verdict is
/// the cases' alone.
#[test]
fn the_last_line_names_the_flag_and_each_check_that_the_image_broke() {
    let device = |broken| run::Ran {
        board: "s31-a".to_owned(),
        built: defaults(),
        level: oer_build_image_build::Level::Size,
        layout_seed: None,
        elfs: Vec::new(),
        broken,
    };
    let passed = [outcome("a", Verdict::Passed)];
    let line = |checks, when| {
        let mut out = Vec::new();
        let verdict = run::summary(
            &SCENARIO,
            (&[device(checks)], when),
            (&passed, None),
            None,
            &mut out,
        );
        assert_eq!(verdict, Verdict::Passed);
        String::from_utf8(out).unwrap()
    };
    assert_eq!(
        line(Vec::new(), WhenBroken::Refused),
        "scenario test: 1 passed\n"
    );
    assert_eq!(
        line(
            vec![broken("futures (Runtime)"), broken("polls (Runtime)")],
            WhenBroken::Named
        ),
        "scenario test: 1 passed; --diagnostic: test-image broke futures (Runtime), polls (Runtime)\n"
    );
}

#[test]
fn a_case_filter_keeps_the_scenarios_order_and_refuses_an_unknown_name() {
    const CASES: &[Case] = &[
        Case {
            name: "a",
            within: Duration::from_secs(60),
            run: |_| Ok(()),
        },
        Case {
            name: "b",
            within: Duration::from_secs(60),
            run: |_| Ok(()),
        },
    ];
    let groups = [crate::Group::any(CASES)];
    let built = crate::build::RoleFeatures::default();
    let select = |names: &[String]| crate::build::select(&SCENARIO, &groups, &built, names);
    let names = |selected: Vec<&Case>| selected.iter().map(|case| case.name).collect::<Vec<_>>();
    assert_eq!(names(select(&[]).unwrap()), ["a", "b"]);
    assert_eq!(
        names(select(&["b".into(), "a".into()]).unwrap()),
        ["a", "b"]
    );
    assert!(select(&["c".into()]).is_err());
}

#[test]
fn the_results_of_a_run_name_no_case_left_out_by_its_build() {
    const PLAIN: &[Case] = &[Case {
        name: "plain",
        within: Duration::from_secs(60),
        run: |_| Ok(()),
    }];
    const SMALL: &[Case] = &[Case {
        name: "small",
        within: Duration::from_secs(60),
        run: |_| Ok(()),
    }];
    let groups = [
        crate::Group::built(&[("dut", &[])], PLAIN),
        crate::Group::built(&[("dut", &["small-ring"])], SMALL),
    ];
    let built = crate::build::RoleFeatures::parse(&SCENARIO, &["small-ring".to_owned()]).unwrap();
    let selected = crate::build::select(&SCENARIO, &groups, &built, &[]).unwrap();
    let (device, link) = Device::new(7);
    thread::spawn(move || serve(device));
    let run = run_cases(link, &selected);
    let outcomes = &run.outcomes;
    let source = crate::source::Source {
        tree: "0123abcd".to_owned(),
        dirty: Vec::new(),
    };
    let file = run::results(
        &source,
        &SCENARIO,
        &[run::Ran {
            board: "s31-a".to_owned(),
            built: defaults(),
            level: oer_build_image_build::Level::Size,
            layout_seed: None,
            elfs: Vec::new(),
            broken: Vec::new(),
        }],
        outcomes,
        &[],
    );
    let text = serde_json::to_string(&file).expect("the file renders");
    assert!(text.contains("\"small\""), "{text}");
    assert!(
        !text.contains("\"plain\""),
        "the left-out case is not named: {text}"
    );
}

#[test]
fn a_case_s_measurements_reach_the_results_with_its_name_and_never_decide_it() {
    fn measured(cx: &mut Cx<'_>) -> Result<(), Failure> {
        cx.measure("throughput", serde_json::json!({ "mbps": 42.5 }));
        Err(Failure::Fail("after measuring".into()))
    }
    let (device, link) = Device::new(7);
    thread::spawn(move || serve(device));
    let board = crate::fakes::FakeBoard::new(Vec::new());
    let built = oer_build_image_bundle::BuildChoice {
        features: Vec::new(),
        default_features: false,
        instrumentation: Vec::new(),
    };
    let mut dut = [crate::dut::Dut::new(
        Some(link),
        &board,
        IMAGE,
        built.clone(),
        RECONNECT,
    )];
    let case = Case {
        name: "load",
        within: Duration::from_secs(60),
        run: measured,
    };
    let ran = run::cases(
        &mut dut,
        &SCENARIO,
        (&[&case], None),
        &NO_EQUIPMENT,
        &mut Vec::new(),
        &mut Vec::new(),
    );
    assert_eq!(
        ran.measurements,
        [run::Measurement {
            case: "load",
            name: "throughput".to_owned(),
            value: serde_json::json!({ "mbps": 42.5 }),
        }]
    );
    let source = crate::source::Source {
        tree: "0123abcd".to_owned(),
        dirty: vec!["soc/espressif/x.rs".to_owned()],
    };
    let file = run::results(
        &source,
        &SCENARIO,
        &[run::Ran {
            board: "s31-a".to_owned(),
            built,
            level: oer_build_image_build::Level::Speed,
            layout_seed: std::num::NonZeroU32::new(7),
            elfs: vec!["dut-runtime.elf".to_owned()],
            broken: vec![broken("futures (Runtime)")],
        }],
        &ran.outcomes,
        &ran.measurements,
    );
    // The file opens with the source the images were built from.
    let text = serde_json::to_string_pretty(&file).expect("the file renders");
    assert!(
        text.starts_with(
            "{\n  \"tree\": \"0123abcd\",\n  \"dirty\": [\n    \"soc/espressif/x.rs\"\n  ],\n"
        ),
        "{text}"
    );
    let results: serde_json::Value = serde_json::from_str(&text).expect("the file parses");
    assert_eq!(results["devices"][0]["role"], "dut");
    assert_eq!(results["devices"][0]["image"], "test-image");
    assert_eq!(results["devices"][0]["board"], "s31-a");
    // What the image was built with: the measuring build, no instrumentation.
    assert_eq!(results["devices"][0]["build"]["default_features"], false);
    assert_eq!(
        results["devices"][0]["build"]["instrumentation"],
        serde_json::json!([])
    );
    assert_eq!(results["devices"][0]["level"], "speed");
    assert_eq!(results["devices"][0]["layout_seed"], 7);
    assert_eq!(results["devices"][0]["elf"][0], "dut-runtime.elf");
    assert_eq!(
        results["devices"][0]["broken_checks"],
        serde_json::json!([{ "check": "futures (Runtime)", "found": "failed: too large" }])
    );
    assert_eq!(results["outcomes"][0]["verdict"], "failed");
    assert_eq!(results["outcomes"][0]["within"], 60);
    assert!(results["outcomes"][0]["seconds"].is_f64());
    assert!(results["outcomes"][0].get("cause").is_none());
    assert_eq!(results["measurements"][0]["case"], "load");
    assert_eq!(results["measurements"][0]["value"]["mbps"], 42.5);
}

#[test]
fn a_scenario_s_image_is_a_package_build_and_a_catalog_build_is_refused() {
    assert_eq!(
        crate::stand::package_choice(&oer_build_image_bundle::Build::Package(defaults())).unwrap(),
        defaults()
    );
    let error = crate::stand::package_choice(&oer_build_image_bundle::Build::EspIdf).unwrap_err();
    assert!(
        error.to_string().contains("ESP-IDF catalog build"),
        "{error}"
    );
}

#[test]
fn a_case_reaches_each_device_by_its_role_and_an_unknown_or_unnamed_one_is_a_defect() {
    const ROLES: &[crate::Role] = &[
        crate::Role::new("receiver", "test-image", &[SERVICE]),
        crate::Role::new("sender", "test-image", &[SERVICE]),
    ];
    const PAIR: Scenario = Scenario::with_roles("pair", ROLES);
    fn both(cx: &mut Cx<'_>) -> Result<(), Failure> {
        let Told(receiver) = cx.device("receiver")?.call(Ask(4), TIMEOUT)?;
        let Told(sender) = cx.device("sender")?.call(Ask(6), TIMEOUT)?;
        check((receiver, sender) == (5, 7), "each device answers its own")?;
        let boots = (
            cx.device("receiver")?.boot().boot_id,
            cx.device("sender")?.boot().boot_id,
        );
        check(boots == (20, 30), "each role its own boot")
    }
    fn unknown(cx: &mut Cx<'_>) -> Result<(), Failure> {
        cx.device("observer").map(drop)
    }
    fn unnamed(cx: &mut Cx<'_>) -> Result<(), Failure> {
        match cx.call(Ask(1), TIMEOUT) {
            Err(Failure::Defect(reason)) if reason.contains("Cx::device") => cx.boot().map(drop),
            other => Err(Failure::Fail(format!("an unnamed call answered {other:?}"))),
        }
    }
    let (receiver, receiver_link) = Device::new(20);
    let (sender, sender_link) = Device::new(30);
    thread::spawn(move || serve(receiver));
    thread::spawn(move || serve(sender));
    let board = crate::fakes::FakeBoard::new(Vec::new());
    let mut duts = [
        crate::dut::Dut::new(Some(receiver_link), &board, IMAGE, defaults(), RECONNECT),
        crate::dut::Dut::new(Some(sender_link), &board, IMAGE, defaults(), RECONNECT),
    ];
    let cases = [
        Case {
            name: "both",
            within: Duration::from_secs(60),
            run: both,
        },
        Case {
            name: "unknown",
            within: Duration::from_secs(60),
            run: unknown,
        },
        Case {
            name: "unnamed",
            within: Duration::from_secs(60),
            run: unnamed,
        },
    ];
    let selected = cases.iter().collect::<Vec<_>>();
    let ran = run::cases(
        &mut duts,
        &PAIR,
        (&selected, None),
        &NO_EQUIPMENT,
        &mut Vec::new(),
        &mut Vec::new(),
    );
    assert_eq!(
        verdicts(&ran.outcomes),
        [("both", 0), ("unknown", 3), ("unnamed", 3)],
        "a call or a boot without a role is the scenario's mistake in a pair"
    );
    assert_eq!(ran.endings.len(), 2);
}

#[test]
fn a_stand_that_gives_another_count_of_devices_runs_no_case() {
    const ROLES: &[crate::Role] = &[
        crate::Role::new("receiver", "test-image", &[SERVICE]),
        crate::Role::new("sender", "test-image", &[SERVICE]),
    ];
    const PAIR: Scenario = Scenario::with_roles("pair", ROLES);
    let (device, link) = Device::new(40);
    thread::spawn(move || serve(device));
    let board = crate::fakes::FakeBoard::new(Vec::new());
    let mut duts = [crate::dut::Dut::new(
        Some(link),
        &board,
        IMAGE,
        defaults(),
        RECONNECT,
    )];
    let case = Case {
        name: "never",
        within: Duration::from_secs(60),
        run: |cx| ask(4)(cx),
    };
    let ran = run::cases(
        &mut duts,
        &PAIR,
        (&[&case], None),
        &NO_EQUIPMENT,
        &mut Vec::new(),
        &mut Vec::new(),
    );
    assert_eq!(verdicts(&ran.outcomes), [("never", 2)]);
    assert_eq!(ran.ended.unwrap().cause, Cause::Stand);
}

/// Run the one case `ask(value)` on a fresh device of boot `boot_id`: its
/// verdict and what the run printed.
fn run_one(boot_id: u64, value: u8) -> (Vec<(&'static str, u8)>, String) {
    let (device, link) = Device::new(boot_id);
    let server = thread::spawn(move || serve(device));
    let case = Case {
        name: "asks",
        within: Duration::from_secs(60),
        run: match value {
            UNASKED => |cx| ask(UNASKED)(cx),
            GAP => |cx| ask(GAP)(cx),
            TORN => |cx| ask(TORN)(cx),
            _ => |cx| ask(7)(cx),
        },
    };
    let board = crate::fakes::FakeBoard::new(Vec::new());
    let mut dut = [crate::dut::Dut::new(
        Some(link),
        &board,
        IMAGE,
        defaults(),
        RECONNECT,
    )];
    let mut out = Vec::new();
    let outcomes = run::cases(
        &mut dut,
        &SCENARIO,
        (&[&case], None),
        &NO_EQUIPMENT,
        &mut out,
        &mut Vec::new(),
    )
    .outcomes;
    drop(dut);
    server.join().unwrap();
    (verdicts(&outcomes), String::from_utf8(out).unwrap())
}

#[test]
fn a_clean_run_prints_no_link_counters() {
    let (verdicts, out) = run_one(30, 7);
    assert_eq!(verdicts, [("asks", 0)]);
    assert_eq!(out, "case asks: passed\n");
}

#[test]
fn an_unasked_message_is_printed_at_the_end_and_decides_nothing() {
    let (verdicts, out) = run_one(31, UNASKED);
    assert_eq!(verdicts, [("asks", 0)]);
    assert_eq!(
        out,
        "case asks: passed\ndevice: boot 000000000000001f: 0 messages missing, 1 unawaited\n"
    );
}

#[test]
fn a_gap_in_the_sequence_is_printed_at_the_end_and_decides_nothing() {
    let (verdicts, out) = run_one(32, GAP);
    assert_eq!(verdicts, [("asks", 0)]);
    assert_eq!(
        out,
        "case asks: passed\ndevice: boot 0000000000000020: 2 messages missing, 0 unawaited\n"
    );
}

#[test]
fn a_torn_frame_is_printed_as_the_link_s_loss_and_decides_nothing() {
    let (verdicts, out) = run_one(33, TORN);
    assert_eq!(verdicts, [("asks", 0)]);
    assert_eq!(
        out,
        "case asks: passed\ndevice: frames the link discarded: torn 1\n"
    );
}

#[test]
fn the_counts_name_every_boot_with_a_loss_or_an_asked_hello_once_and_only_the_decoder_s_losses() {
    use oer_board_host_link::{BootStats, Health};
    let stats = |boot_id, missing, unawaited| BootStats {
        boot_id: Some(boot_id),
        missing,
        unawaited,
        hello_asks: 0,
    };
    let quiet = Health {
        counters: oer_board_host_link::Counters {
            frames: 40,
            text: 7,
            ..Default::default()
        },
        boots: 3,
        running: Some(stats(3, 0, 0)),
        past: vec![stats(1, 0, 0)],
        notes_lost: 9,
    };
    let mut counts = run::Counts::default();
    counts.add(&quiet);
    assert_eq!(counts.lines(), Vec::<String>::new());
    counts.add(&Health {
        counters: oer_board_host_link::Counters {
            corrupt: 2,
            overlong: 1,
            ..quiet.counters
        },
        running: Some(stats(3, 0, 4)),
        past: vec![stats(1, 5, 0), stats(2, 0, 0)],
        ..quiet.clone()
    });
    // A console reopened on boot 3 counts it again.
    counts.add(&Health {
        counters: oer_board_host_link::Counters {
            corrupt: 1,
            ..Default::default()
        },
        running: Some(stats(3, 2, 1)),
        past: Vec::new(),
        ..quiet.clone()
    });
    // Boot 4 lost nothing but its Hello: the link asked for it three
    // times, and a second link on it once more.
    for asks in [3, 1] {
        counts.add(&Health {
            running: Some(BootStats {
                hello_asks: asks,
                ..stats(4, 0, 0)
            }),
            past: Vec::new(),
            ..quiet.clone()
        });
    }
    assert_eq!(
        counts.lines(),
        [
            "boot 0000000000000001: 5 messages missing, 0 unawaited",
            "boot 0000000000000003: 2 messages missing, 5 unawaited",
            "boot 0000000000000004: 0 messages missing, 0 unawaited, Hello after 4 asks",
            "frames the link discarded: corrupt 3, overlong 1",
        ]
    );
}

/// Run `case` on the fake board's device, which runs the test image on
/// boot 50 and whose reset restarts it into boot 101: the verdicts, what the
/// run printed and the device's diagnostic lines it printed.
fn run_resetting(case: Case) -> (Vec<(&'static str, u8)>, String, String) {
    let (device, link) = Device::new(50);
    let server = thread::spawn(move || serve(device));
    let mut board = crate::fakes::FakeBoard::new(vec![crate::fakes::rts(true)]);
    board.image_up.set(true);
    board.hello = hello;
    board.serve = answer;
    let mut dut = [crate::dut::Dut::new(
        Some(link),
        &board,
        IMAGE,
        defaults(),
        RECONNECT,
    )];
    let (mut out, mut notes) = (Vec::new(), Vec::new());
    let outcomes = run::cases(
        &mut dut,
        &SCENARIO,
        (&[&case], None),
        &NO_EQUIPMENT,
        &mut out,
        &mut notes,
    )
    .outcomes;
    drop(dut);
    server.join().unwrap();
    (
        verdicts(&outcomes),
        String::from_utf8(out).unwrap(),
        String::from_utf8(notes).unwrap(),
    )
}

#[test]
fn what_a_link_counted_before_a_reset_is_printed_beside_the_last_link_s() {
    let (verdicts, out, notes) = run_resetting(Case {
        name: "resets",
        within: Duration::from_secs(60),
        run: |cx| {
            ask(UNASKED)(cx)?;
            check(cx.reset()?.boot_id == 101, "the reset's boot")?;
            ask(UNASKED)(cx)
        },
    });
    assert_eq!(verdicts, [("resets", 0)]);
    assert_eq!(
        out,
        "case resets: passed\n\
         device: boot 0000000000000032: 0 messages missing, 1 unawaited\n\
         device: boot 0000000000000065: 0 messages missing, 1 unawaited\n"
    );
    assert_eq!(notes, "");
}

#[test]
fn a_diagnostic_line_written_before_a_reset_is_printed() {
    let (verdicts, out, notes) = run_resetting(Case {
        name: "resets",
        within: Duration::from_secs(60),
        run: |cx| {
            ask(NOTE)(cx)?;
            cx.reset().map(drop)
        },
    });
    assert_eq!(verdicts, [("resets", 0)]);
    assert_eq!(out, "case resets: passed\n");
    assert_eq!(notes, "device: written before the reset\n");
}

#[test]
fn a_clean_run_with_a_reset_prints_no_counters_and_no_notes() {
    let (verdicts, out, notes) = run_resetting(Case {
        name: "resets",
        within: Duration::from_secs(60),
        run: |cx| {
            ask(7)(cx)?;
            cx.reset()?;
            ask(7)(cx)
        },
    });
    assert_eq!(verdicts, [("resets", 0)]);
    assert_eq!(out, "case resets: passed\n");
    assert_eq!(notes, "");
}

/// A reset whose boot says no Hello, nor on a console opened anew: the case
/// is not judged, and the run's result keeps the board's examination
/// beside it, under the case's name.
#[test]
fn the_examination_of_a_board_that_said_no_hello_is_kept_beside_the_case() {
    let (device, link) = Device::new(50);
    let server = thread::spawn(move || serve(device));
    let mut board = crate::fakes::FakeBoard::new(vec![crate::fakes::rts(false)]);
    board.image_up.set(true);
    board.hello = hello;
    board.serve = answer;
    let mut dut = [crate::dut::Dut::new(
        Some(link),
        &board,
        IMAGE,
        defaults(),
        RECONNECT,
    )];
    let case = Case {
        name: "silent",
        within: Duration::from_secs(60),
        run: |cx| cx.reset().map(drop),
    };
    let (mut out, mut notes) = (Vec::new(), Vec::new());
    let run = run::cases(
        &mut dut,
        &SCENARIO,
        (&[&case], None),
        &NO_EQUIPMENT,
        &mut out,
        &mut notes,
    );
    drop(dut);
    server.join().unwrap();
    assert_eq!(board.examined.get(), 1);
    assert!(
        matches!(&run.outcomes[0].verdict, run::Verdict::NotJudged(_, reason) if reason.contains("record")),
        "{:?}",
        run.outcomes
    );
    let kept = run
        .measurements
        .iter()
        .find(|measurement| measurement.case == "silent" && measurement.name.ends_with("/no-hello"))
        .expect("the record beside the case");
    assert_eq!(kept.value["examination"]["reset_cause"], 3);
}

/// Functions by the thousand: `f0` holds 0 to 999.
struct ByThousand;

impl oer_analysis_profile::Code for ByThousand {
    fn at(
        &self,
        address: oer_portable_values_address_space::Address<
            oer_portable_values_address_space::Image,
        >,
    ) -> oer_analysis_elf::Result<Option<oer_analysis_profile::Site>> {
        Ok(Some(oer_analysis_profile::Site {
            function: format!("f{}", address.get() / 1000),
            inlined: Vec::new(),
        }))
    }
}

/// A device that serves the sampler beside its service: it tells ticks before the answer to each
/// of the case's two requests, and the session's last ones in two events behind its stop, the
/// second with what the device says of the session at `last`.
fn serve_sampled(mut device: Device, started: sampler::Started, last: sampler::Session) {
    use sampler::{Session, Start, Stop, Stopping, Tick, Told as Ticks};
    device.hello(hello());
    let told = |pcs: &[u32], session| Ticks {
        ticks: pcs
            .iter()
            .map(|pc| Tick {
                pc: *pc,
                caller: None,
                level: 0,
                // The device runs hart 1, which waits at one place.
                beside: Some(5000),
            })
            .collect(),
        session,
    };
    let mut between = vec![&[2001][..], &[1, 2, 3]];
    let mut opened = 0;
    while let Some(request) = device.request() {
        if let Some(GetImageKeys { first }) = request.decode() {
            let keys = SERVED.iter().copied().skip(usize::from(first)).take(1);
            let page = ImageKeyPage {
                first,
                total: SERVED.len() as u16,
                keys: keys.collect(),
            };
            device.send(request.request_id, &page);
        } else if let Some(Start { period_micros }) = request.decode() {
            assert_eq!(period_micros, 250);
            opened = request.request_id;
            device.send(opened, &started);
        } else if let Some(Stop) = request.decode() {
            device.send(request.request_id, &Stopping::Asked);
            device.event(opened, &told(&[1001, 1002], Session::Runs));
            // The frame that had the account did not come.
            if last == Session::Runs {
                device.sequence += 1;
            }
            device.event(opened, &told(&[1], last));
        } else if let Some(Ask(value)) = request.decode() {
            if started == sampler::Started::Started {
                let pcs = between.pop().expect("two requests are asked");
                device.event(opened, &told(pcs, Session::Runs));
            }
            device.send(request.request_id, &Told(value + 1));
        } else {
            device.unanswered();
        }
    }
}

/// A session of a hundred ticks that ended as it was asked.
const ENDED: sampler::Session = sampler::Session::Ended(sampler::Account {
    ticks: 100,
    missed: 1,
    end: sampler::End::Stopped,
});

/// Run two requests profiled on a device whose sampler answers `started`, and
/// `last` once it is stopped: the verdicts, and what was printed.
fn run_profiled(
    started: sampler::Started,
    last: sampler::Session,
) -> (Vec<(&'static str, u8)>, String) {
    let (device, link) = Device::new(60);
    let server = thread::spawn(move || serve_sampled(device, started, last));
    let board = crate::fakes::FakeBoard::new(Vec::new());
    let profile = crate::profile::Profile::new(Duration::from_micros(250), &ByThousand);
    let mut dut = [
        crate::dut::Dut::new(Some(link), &board, IMAGE, defaults(), RECONNECT)
            .with_profile(Some(profile)),
    ];
    let case = Case {
        name: "asks",
        within: Duration::from_secs(60),
        run: |cx| {
            check(cx.call(Ask(9), TIMEOUT)? == Told(10), "the first answer")?;
            check(cx.call(Ask(4), TIMEOUT)? == Told(5), "the second answer")
        },
    };
    let mut out = Vec::new();
    let ran = run::cases(
        &mut dut,
        &SCENARIO,
        (&[&case], None),
        &NO_EQUIPMENT,
        &mut out,
        &mut Vec::new(),
    );
    drop(dut);
    server.join().unwrap();
    (verdicts(&ran.outcomes), String::from_utf8(out).unwrap())
}

#[test]
fn a_profile_has_the_ticks_told_beside_the_case_s_requests_and_to_its_account() {
    let (verdicts, out) = run_profiled(sampler::Started::Started, ENDED);
    assert_eq!(verdicts, [("asks", 0)]);
    // Seven samples in four events: four of `f0`, two of `f1`, one of `f2`.
    for line in [
        "profile of asks, device:",
        "100 ticks, 1 missed, 7 samples",
        " 57.1 %   57.1 %  f0",
        " 28.6 %   28.6 %  f1",
        " 14.3 %   14.3 %  f2",
        "hart 1: 100 ticks, 1 missed, 7 samples",
        "    -  100.0 %  100.0 %  f5",
        "case asks: passed",
    ] {
        assert!(out.contains(line), "{line}: {out}");
    }
}

#[test]
fn a_sampler_that_does_not_start_is_said_and_decides_nothing() {
    let (verdicts, out) = run_profiled(sampler::Started::PeriodRefused, ENDED);
    assert_eq!(verdicts, [("asks", 0)]);
    assert!(
        out.contains("no table: the sampler takes no period of 250 us"),
        "{out}"
    );
}

/// A session whose account is lost on the way gives no table of what came.
#[test]
fn a_session_without_an_account_is_said_and_gives_no_table() {
    let (verdicts, out) = run_profiled(sampler::Started::Started, sampler::Session::Runs);
    assert_eq!(verdicts, [("asks", 0)]);
    let gap = "no table: 1 frames did not come in the midst of a stream";
    assert!(out.contains(gap), "{out}");
    assert!(!out.contains(" samples"), "{out}");
}

/// What the device did refutes its case, and what nobody could see of it judges nothing.
#[test]
fn a_boot_that_stays_or_comes_instead_fails_its_case_and_one_not_reached_is_not_judged() {
    use crate::finish::Board as _;
    fn restarts(cx: &mut Cx<'_>) -> Result<(), Failure> {
        cx.follow_restart().map(drop)
    }
    fn goes_on(cx: &mut Cx<'_>) -> Result<(), Failure> {
        cx.console_returned()
    }
    // Which boot answers behind the case's, or nobody.
    let verdict = |run, answers: Option<u64>| {
        let mut board = crate::fakes::FakeBoard::new(Vec::new());
        (board.hello, board.serve) = (hello, answer);
        board.image_up.set(true);
        let mut duts = [dut(board.connect().unwrap(), &board)];
        match answers {
            Some(boot) => board.boots.set(boot),
            None => board.image_up.set(false),
        }
        let case = Case {
            name: "case",
            within: Duration::from_secs(60),
            run,
        };
        let ran = run::cases(
            &mut duts,
            &SCENARIO,
            (&[&case], None),
            &NO_EQUIPMENT,
            &mut Vec::new(),
            &mut Vec::new(),
        );
        ran.outcomes.into_iter().next().unwrap().verdict
    };
    assert_eq!(verdict(restarts, Some(101)), Verdict::Passed);
    assert_eq!(verdict(goes_on, Some(100)), Verdict::Passed);
    for (run, answers) in [(restarts as fn(&mut Cx<'_>) -> _, 100), (goes_on, 101)] {
        let verdict = verdict(run, Some(answers));
        assert!(matches!(verdict, Verdict::Failed(_)), "{verdict:?}");
    }
    for run in [restarts as fn(&mut Cx<'_>) -> _, goes_on] {
        let verdict = verdict(run, None);
        assert!(
            matches!(verdict, Verdict::NotJudged(crate::Cause::Link, _)),
            "{verdict:?}"
        );
    }
}
