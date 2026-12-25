use std::{thread, time::Duration};

/// The build of a test's image: the package's defaults.
fn defaults() -> oer_build_image_bundle::BuildChoice {
    oer_build_image_bundle::BuildChoice {
        features: Vec::new(),
        default_features: true,
        instrumentation: Vec::new(),
    }
}

use oer_build_image_build::images::WhenBroken;
use oer_hil_host_link::test_support::{Device, HELLO};
use oer_hil_services_profile::sampler;
use oer_protocols_hil_protocol::{
    Endpoint, Key, Message, WireKind,
    base::{
        BootEvidence, End, GetBootStatus, GetImageKeys, Hello, ImageKeyPage, RejectReason,
        Rejected, ResetReason, digest, sorted_keys,
    },
};
use serde::{Deserialize, Serialize};

use crate::dut::RECONNECT;
use crate::fakes::NO_EQUIPMENT;
use crate::{Case, Cleanup, Cx, Failure, Outcome, Scenario, Verdict, check, run};

/// The timeout of a case's request: virtual, the link's clock moves only
/// when its device lets a request go unanswered.
const TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, postcard_schema::Schema)]
struct Ask(u8);
impl Message for Ask {
    const PATH: &'static str = "test/ask";
    const WIRE_KIND: WireKind = WireKind::Command;
}
impl Endpoint for Ask {
    type Response = Told;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, postcard_schema::Schema)]
struct Told(u8);
impl Message for Told {
    const PATH: &'static str = "test/told";
}

const SERVICE: &[Key] = &[Ask::KEY, Told::KEY];
pub(crate) const SCENARIO: Scenario = Scenario::new("test", "test-image", &[SERVICE]);

/// Run `cases` on the device behind `link`.
fn run_cases(link: oer_hil_host_link::Link, cases: &[&Case]) -> Vec<Outcome> {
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
        cases,
        &NO_EQUIPMENT,
        &mut Vec::new(),
        &mut Vec::new(),
    )
    .outcomes
}

/// The device behind `link` of `board`, which runs the tests' image.
pub(crate) fn dut<'a>(
    link: oer_hil_host_link::Link,
    board: &'a crate::fakes::FakeBoard,
) -> crate::dut::Dut<'a> {
    crate::dut::Dut::new(Some(link), board, IMAGE, defaults(), RECONNECT)
}

/// The identity of the image the tests built.
const IMAGE: u32 = 0x5eed_0001;

/// The image's capability set: the service's keys, ascending.
const SERVED: [Key; 2] = sorted_keys([Ask::KEY, Told::KEY]);

/// The Hello of the built image, which serves the test service.
fn hello() -> Hello {
    Hello {
        keys: SERVED.len() as u16,
        keys_digest: digest(&SERVED),
        image_crc32: IMAGE,
    }
}

/// Say Hello and [`answer`].
pub(crate) fn serve(mut device: Device) {
    device.send(0, hello());
    answer(device);
}

/// Serve the image's key pages, then answer `Ask(n)` with `Told(n + 1)`,
/// refuse `Ask(0)`, leave `Ask(1)` and any other request unanswered and
/// reboot on `Ask(2)`. Before
/// its answer, `Ask(UNASKED)` sends a message nobody asked for, `Ask(GAP)`
/// skips two numbers of its sequence, `Ask(TORN)` writes a torn frame and
/// `Ask(NOTE)` a line of text.
fn answer(mut device: Device) {
    while let Some(request) = device.request() {
        if let Some(GetImageKeys { first }) = request.decode() {
            let keys = SERVED
                .iter()
                .copied()
                .skip(usize::from(first))
                .take(1)
                .collect();
            device.send(
                request.request_id,
                ImageKeyPage {
                    first,
                    total: SERVED.len() as u16,
                    keys,
                },
            );
        } else if let Some(GetBootStatus) = request.decode() {
            device.send(
                request.request_id,
                BootEvidence {
                    reset_reason: ResetReason::Software,
                    raw_reset_reason: 12,
                    raw_reset_reason_hart1: 0,
                    stood: [oer_protocols_hil_protocol::base::Stood::Held; 2],
                    end: End::Unrecorded,
                    starts: 1,
                },
            );
        } else if let Some(Ask(value)) = request.decode() {
            match value {
                0 => device.send(request.request_id, Rejected(RejectReason::Busy)),
                1 => device.unanswered(),
                2 => device.reboot(device.boot_id + 1, hello()),
                _ => {
                    match value {
                        UNASKED => device.send(0, Told(0)),
                        GAP => device.sequence += 2,
                        TORN => device.write(&[0, 0x05, 1, 2, 0]),
                        NOTE => device.write(b"\nwritten before the reset\n"),
                        _ => {}
                    }
                    device.send(request.request_id, Told(value + 1));
                }
            }
        } else {
            device.unanswered();
        }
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

fn verdicts(outcomes: &[Outcome]) -> Vec<(Option<&'static str>, u8)> {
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
            run: |cx| ask(7)(cx),
        },
        Case {
            name: "refused",
            run: |cx| ask(0)(cx),
        },
        Case {
            name: "reboots",
            run: |cx| ask(2)(cx),
        },
        Case {
            name: "after-reboot",
            run: |cx| {
                check(cx.boot()?.boot_id == 11, "the case runs on the new boot")?;
                ask(9)(cx)
            },
        },
    ];
    let selected = cases.iter().collect::<Vec<_>>();
    let outcomes = run_cases(link, &selected);
    assert_eq!(
        verdicts(&outcomes),
        [
            (Some("answers"), 0),
            (Some("refused"), 1),
            (Some("reboots"), 1),
            (Some("after-reboot"), 0)
        ],
        "{outcomes:?}"
    );
    server.join().unwrap();
}

#[test]
fn a_reboot_prints_how_the_previous_boot_ended() {
    let (device, link) = Device::new(10);
    let server = thread::spawn(move || serve(device));
    let cases = [Case {
        name: "reboots",
        run: |cx| ask(2)(cx),
    }];
    let selected = cases.iter().collect::<Vec<_>>();
    let board = crate::fakes::FakeBoard::new(Vec::new());
    let mut dut = [crate::dut::Dut::new(
        Some(link),
        &board,
        IMAGE,
        defaults(),
        RECONNECT,
    )];
    let mut out = Vec::new();
    run::cases(
        &mut dut,
        &SCENARIO,
        &selected,
        &NO_EQUIPMENT,
        &mut out,
        &mut Vec::new(),
    );
    let out = String::from_utf8(out).unwrap();
    assert!(
        out.contains("boot 000000000000000b: the previous boot ended with reset Software (raw 12), Unrecorded, the harts [Held, Held]; starts in a row: 1"),
        "{out}"
    );
    drop(dut);
    server.join().unwrap();
}

#[test]
fn an_unconfirmed_request_leaves_the_rest_of_its_boot_incomplete() {
    let (device, link) = Device::new(20);
    let server = thread::spawn(move || serve(device));
    let cases = [
        Case {
            name: "silent",
            run: |cx| ask(1)(cx),
        },
        Case {
            name: "next",
            run: |cx| ask(7)(cx),
        },
    ];
    let selected = cases.iter().collect::<Vec<_>>();
    let outcomes = run_cases(link, &selected);
    assert_eq!(
        verdicts(&outcomes),
        [(Some("silent"), 2), (Some("next"), 2)],
        "{outcomes:?}"
    );
    server.join().unwrap();
}

#[test]
fn a_console_that_answers_is_told_from_a_silent_one_after_a_lost_response() {
    use crate::fakes::{Behavior, device};
    use crate::run::print_link_probe;
    use oer_protocols_hil_protocol::base::{GetLinkHealth, LinkHealth};

    let probe = |link: &oer_hil_host_link::Link| {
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
    answering.send(0, hello());
    let server = thread::spawn(move || {
        while let Some(request) = answering.request() {
            if request.decode::<GetLinkHealth>().is_some() {
                answering.send(
                    request.request_id,
                    LinkHealth {
                        rx_frames: 9,
                        rx_cobs_errors: 0,
                        rx_checksum_errors: 0,
                        rx_decode_errors: 0,
                        rx_overflows: 0,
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
        device.send(
            0,
            Hello {
                image_crc32: IMAGE + 1,
                ..hello()
            },
        );
        while device.request().is_some() {
            device.unanswered();
        }
    });
    let cases = [Case {
        name: "answers",
        run: |cx| ask(7)(cx),
    }];
    let selected = cases.iter().collect::<Vec<_>>();
    let outcomes = run_cases(link, &selected);
    let [
        Outcome {
            case: None,
            verdict: Verdict::Incomplete(reason),
        },
    ] = outcomes.as_slice()
    else {
        panic!("{outcomes:?}");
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
        device.send(
            0,
            Hello {
                keys_digest: digest(&[]),
                image_crc32: IMAGE,
                ..HELLO
            },
        );
        while device.request().is_some() {
            device.unanswered();
        }
    });
    let cases = [Case {
        name: "answers",
        run: |cx| ask(7)(cx),
    }];
    let selected = cases.iter().collect::<Vec<_>>();
    let outcomes = run_cases(link, &selected);
    assert_eq!(verdicts(&outcomes), [(None, 2)], "{outcomes:?}");
    let Verdict::Incomplete(reason) = &outcomes[0].verdict else {
        panic!("{outcomes:?}");
    };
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
        keys_digest: digest(&SERVED) ^ 1,
        ..hello()
    };
    let three = Hello { keys: 3, ..hello() };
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
            device.send(0, hello);
            let mut pages = pages.into_iter();
            let mut asked = false;
            while let Some(request) = device.request() {
                if request.decode::<GetImageKeys>().is_some() {
                    match pages.next() {
                        Some(page) => device.send(request.request_id, page),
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
            run: |cx| ask(7)(cx),
        }];
        let selected = cases.iter().collect::<Vec<_>>();
        let outcomes = run_cases(link, &selected);
        assert_eq!(verdicts(&outcomes), [(None, 2)], "{what}: {outcomes:?}");
        assert!(!server.join().unwrap(), "{what}: a case ran");
    }
}

#[test]
fn a_failure_outranks_an_incomplete_case_and_no_case_is_no_pass() {
    let outcome = |case, verdict| Outcome {
        case: Some(case),
        verdict,
    };
    let mut out = Vec::new();
    let verdict = run::summary(
        &SCENARIO,
        NONE,
        &[
            outcome("a", Verdict::Incomplete("link".into())),
            outcome("b", Verdict::Fail("wrong".into())),
            outcome("c", Verdict::Pass),
        ],
        Some(&Cleanup::Clean),
        &mut out,
    );
    assert_eq!(verdict, Verdict::Fail("wrong".into()));
    let text = String::from_utf8(out).unwrap();
    assert_eq!(
        text,
        "cleanup: clean\nscenario test: 1 pass, 1 fail, 1 incomplete\n"
    );
    let incomplete = run::summary(
        &SCENARIO,
        NONE,
        &[outcome("a", Verdict::Incomplete("x".into()))],
        None,
        &mut Vec::new(),
    );
    assert_eq!(incomplete.exit_code(), 2);
    assert_eq!(
        run::summary(&SCENARIO, NONE, &[], None, &mut Vec::new()).exit_code(),
        2
    );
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
        layout_seed: None,
        elfs: Vec::new(),
        broken,
    };
    let passed = [Outcome {
        case: Some("a"),
        verdict: Verdict::Pass,
    }];
    let line = |checks, when| {
        let mut out = Vec::new();
        let verdict = run::summary(
            &SCENARIO,
            (&[device(checks)], when),
            &passed,
            None,
            &mut out,
        );
        assert_eq!(verdict, Verdict::Pass);
        String::from_utf8(out).unwrap()
    };
    assert_eq!(
        line(Vec::new(), WhenBroken::Refused),
        "scenario test: 1 pass, 0 fail, 0 incomplete\n"
    );
    assert_eq!(
        line(
            vec![broken("futures (Runtime)"), broken("polls (Runtime)")],
            WhenBroken::Named
        ),
        "scenario test: 1 pass, 0 fail, 0 incomplete; --diagnostic: test-image broke futures (Runtime), polls (Runtime)\n"
    );
}

#[test]
fn a_case_filter_keeps_the_scenarios_order_and_refuses_an_unknown_name() {
    const CASES: &[Case] = &[
        Case {
            name: "a",
            run: |_| Ok(()),
        },
        Case {
            name: "b",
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
        run: |_| Ok(()),
    }];
    const SMALL: &[Case] = &[Case {
        name: "small",
        run: |_| Ok(()),
    }];
    let groups = [
        crate::Group::for_role("dut", &[], PLAIN),
        crate::Group::for_role("dut", &["small-ring"], SMALL),
    ];
    let built = crate::build::RoleFeatures::parse(&SCENARIO, &["small-ring".to_owned()]).unwrap();
    let selected = crate::build::select(&SCENARIO, &groups, &built, &[]).unwrap();
    let (device, link) = Device::new(7);
    thread::spawn(move || serve(device));
    let outcomes = run_cases(link, &selected);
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
            layout_seed: None,
            elfs: Vec::new(),
            broken: Vec::new(),
        }],
        &outcomes,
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
        run: measured,
    };
    let ran = run::cases(
        &mut dut,
        &SCENARIO,
        &[&case],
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
    assert_eq!(results["devices"][0]["layout_seed"], 7);
    assert_eq!(results["devices"][0]["elf"][0], "dut-runtime.elf");
    assert_eq!(
        results["devices"][0]["broken_checks"],
        serde_json::json!([{ "check": "futures (Runtime)", "found": "failed: too large" }])
    );
    assert_eq!(results["outcomes"][0]["verdict"], "fail");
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
fn a_case_reaches_each_device_by_its_role_and_an_unknown_or_unnamed_one_is_incomplete() {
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
            Err(Failure::Incomplete(reason)) if reason.contains("Cx::device") => {
                cx.boot().map(drop)
            }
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
            run: both,
        },
        Case {
            name: "unknown",
            run: unknown,
        },
        Case {
            name: "unnamed",
            run: unnamed,
        },
    ];
    let selected = cases.iter().collect::<Vec<_>>();
    let ran = run::cases(
        &mut duts,
        &PAIR,
        &selected,
        &NO_EQUIPMENT,
        &mut Vec::new(),
        &mut Vec::new(),
    );
    assert_eq!(
        verdicts(&ran.outcomes),
        [
            (Some("both"), 0),
            (Some("unknown"), 2),
            (Some("unnamed"), 2)
        ],
        "a call or a boot without a role is incomplete in a pair"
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
        run: |cx| ask(4)(cx),
    };
    let ran = run::cases(
        &mut duts,
        &PAIR,
        &[&case],
        &NO_EQUIPMENT,
        &mut Vec::new(),
        &mut Vec::new(),
    );
    assert_eq!(verdicts(&ran.outcomes), [(None, 2)]);
}

/// Run the one case `ask(value)` on a fresh device of boot `boot_id`: its
/// verdict and what the run printed.
fn run_one(boot_id: u64, value: u8) -> (Vec<(Option<&'static str>, u8)>, String) {
    let (device, link) = Device::new(boot_id);
    let server = thread::spawn(move || serve(device));
    let case = Case {
        name: "asks",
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
        &[&case],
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
    assert_eq!(verdicts, [(Some("asks"), 0)]);
    assert_eq!(out, "case asks: pass\n");
}

#[test]
fn an_unasked_message_is_printed_at_the_end_and_decides_nothing() {
    let (verdicts, out) = run_one(31, UNASKED);
    assert_eq!(verdicts, [(Some("asks"), 0)]);
    assert_eq!(
        out,
        "case asks: pass\ndevice: boot 000000000000001f: 0 messages missing, 1 unawaited\n"
    );
}

#[test]
fn a_gap_in_the_sequence_is_printed_at_the_end_and_decides_nothing() {
    let (verdicts, out) = run_one(32, GAP);
    assert_eq!(verdicts, [(Some("asks"), 0)]);
    assert_eq!(
        out,
        "case asks: pass\ndevice: boot 0000000000000020: 2 messages missing, 0 unawaited\n"
    );
}

#[test]
fn a_torn_frame_is_printed_as_the_decoder_s_loss_and_decides_nothing() {
    let (verdicts, out) = run_one(33, TORN);
    assert_eq!(verdicts, [(Some("asks"), 0)]);
    assert_eq!(
        out,
        "case asks: pass\ndevice: frames the decoder discarded: cobs_errors 1\n"
    );
}

#[test]
fn the_counts_name_every_boot_with_a_loss_or_an_asked_hello_once_and_only_the_decoder_s_losses() {
    use oer_hil_host_link::{BootStats, Health};
    let stats = |boot_id, missing, unawaited| BootStats {
        boot_id,
        missing,
        unawaited,
        hello_asks: 0,
    };
    let quiet = Health {
        counters: oer_protocols_hil_protocol::DecodeCounters {
            frames: 40,
            framing_version_errors: 1,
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
        counters: oer_protocols_hil_protocol::DecodeCounters {
            checksum_errors: 2,
            overflows: 1,
            ..quiet.counters
        },
        running: Some(stats(3, 0, 4)),
        past: vec![stats(1, 5, 0), stats(2, 0, 0)],
        ..quiet.clone()
    });
    // A console reopened on boot 3 counts it again.
    counts.add(&Health {
        counters: oer_protocols_hil_protocol::DecodeCounters {
            checksum_errors: 1,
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
            "frames the decoder discarded: checksum_errors 3, overflows 1",
        ]
    );
}

/// Run `case` on the fake board's device, which runs the test image on
/// boot 50 and whose reset restarts it into boot 101: the verdicts, what the
/// run printed and the device's diagnostic lines it printed.
fn run_resetting(case: Case) -> (Vec<(Option<&'static str>, u8)>, String, String) {
    let (device, link) = Device::new(50);
    let server = thread::spawn(move || serve(device));
    let mut board = crate::fakes::FakeBoard::new(vec![crate::fakes::rts(true, true)]);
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
        &[&case],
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
        run: |cx| {
            ask(UNASKED)(cx)?;
            check(cx.reset()?.boot_id == 101, "the reset's boot")?;
            ask(UNASKED)(cx)
        },
    });
    assert_eq!(verdicts, [(Some("resets"), 0)]);
    assert_eq!(
        out,
        "case resets: pass\n\
         device: boot 0000000000000032: 0 messages missing, 1 unawaited\n\
         device: boot 0000000000000065: 0 messages missing, 1 unawaited\n"
    );
    assert_eq!(notes, "");
}

#[test]
fn a_diagnostic_line_written_before_a_reset_is_printed() {
    let (verdicts, out, notes) = run_resetting(Case {
        name: "resets",
        run: |cx| {
            ask(NOTE)(cx)?;
            cx.reset().map(drop)
        },
    });
    assert_eq!(verdicts, [(Some("resets"), 0)]);
    assert_eq!(out, "case resets: pass\n");
    assert_eq!(notes, "device: text: written before the reset\n");
}

#[test]
fn a_clean_run_with_a_reset_prints_no_counters_and_no_notes() {
    let (verdicts, out, notes) = run_resetting(Case {
        name: "resets",
        run: |cx| {
            ask(7)(cx)?;
            cx.reset()?;
            ask(7)(cx)
        },
    });
    assert_eq!(verdicts, [(Some("resets"), 0)]);
    assert_eq!(out, "case resets: pass\n");
    assert_eq!(notes, "");
}

/// A reset whose boot says no Hello, nor on a console opened anew: the case
/// is incomplete, and the run's result keeps the board's examination
/// beside it, under the case's name.
#[test]
fn the_examination_of_a_board_that_said_no_hello_is_kept_beside_the_case() {
    let (device, link) = Device::new(50);
    let server = thread::spawn(move || serve(device));
    let mut board = crate::fakes::FakeBoard::new(vec![crate::fakes::rts(true, false)]);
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
        run: |cx| cx.reset().map(drop),
    };
    let (mut out, mut notes) = (Vec::new(), Vec::new());
    let run = run::cases(
        &mut dut,
        &SCENARIO,
        &[&case],
        &NO_EQUIPMENT,
        &mut out,
        &mut notes,
    );
    drop(dut);
    server.join().unwrap();
    assert_eq!(board.examined.get(), 1);
    assert!(
        matches!(&run.outcomes[0].verdict, run::Verdict::Incomplete(reason) if reason.contains("record")),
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

/// A device that serves the sampler beside its service: the ticks are taken
/// before each of the case's two requests is waited for, and the session's
/// last ones in two answers, the first without its end and the second with
/// what the device says of the session at `last`.
fn serve_sampled(mut device: Device, started: sampler::Started, last: sampler::Session) {
    use sampler::{Session, Start, Stop, Stopping, Take, Taken, Tick};
    device.send(0, hello());
    let taken = |pcs: &[u32], session| Taken {
        ticks: pcs
            .iter()
            .map(|pc| Tick {
                pc: *pc,
                caller: None,
                level: 0,
            })
            .collect(),
        session,
    };
    let mut answers = vec![
        taken(&[1], last),
        taken(&[1001, 1002], Session::Runs),
        taken(&[2001], Session::Runs),
        taken(&[1, 2, 3], Session::Runs),
    ];
    while let Some(request) = device.request() {
        if let Some(GetImageKeys { first }) = request.decode() {
            let keys = SERVED.iter().copied().skip(usize::from(first)).take(1);
            let page = ImageKeyPage {
                first,
                total: SERVED.len() as u16,
                keys: keys.collect(),
            };
            device.send(request.request_id, page);
        } else if let Some(Start { period_micros }) = request.decode() {
            assert_eq!(period_micros, 250);
            device.send(request.request_id, started);
        } else if let Some(Stop) = request.decode() {
            device.send(request.request_id, Stopping::Asked);
        } else if let Some(Take) = request.decode() {
            let taken = answers.pop().expect("four answers are asked for");
            device.send(request.request_id, taken);
        } else if let Some(Ask(value)) = request.decode() {
            device.send(request.request_id, Told(value + 1));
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
) -> (Vec<(Option<&'static str>, u8)>, String) {
    let (device, link) = Device::new(60);
    let server = thread::spawn(move || serve_sampled(device, started, last));
    let board = crate::fakes::FakeBoard::new(Vec::new());
    let profile =
        crate::profile::Profile::new(Duration::from_micros(250), &ByThousand).pausing(|_| {});
    let mut dut = [
        crate::dut::Dut::new(Some(link), &board, IMAGE, defaults(), RECONNECT)
            .with_profile(Some(profile)),
    ];
    let case = Case {
        name: "asks",
        run: |cx| {
            check(cx.call(Ask(9), TIMEOUT)? == Told(10), "the first answer")?;
            check(cx.call(Ask(4), TIMEOUT)? == Told(5), "the second answer")
        },
    };
    let mut out = Vec::new();
    let ran = run::cases(
        &mut dut,
        &SCENARIO,
        &[&case],
        &NO_EQUIPMENT,
        &mut out,
        &mut Vec::new(),
    );
    drop(dut);
    server.join().unwrap();
    (verdicts(&ran.outcomes), String::from_utf8(out).unwrap())
}

#[test]
fn a_profile_is_taken_with_the_case_s_requests_and_to_its_account() {
    let (verdicts, out) = run_profiled(sampler::Started::Started, ENDED);
    assert_eq!(verdicts, [(Some("asks"), 0)]);
    // Seven samples in four answers: four of `f0`, two of `f1`, one of `f2`.
    for line in [
        "profile of asks, device:",
        "100 ticks, 1 missed, 7 samples",
        " 57.1 %   57.1 %  f0",
        " 28.6 %   28.6 %  f1",
        " 14.3 %   14.3 %  f2",
        "case asks: pass",
    ] {
        assert!(out.contains(line), "{line}: {out}");
    }
}

#[test]
fn a_sampler_that_does_not_start_is_said_and_decides_nothing() {
    let (verdicts, out) = run_profiled(sampler::Started::PeriodRefused, ENDED);
    assert_eq!(verdicts, [(Some("asks"), 0)]);
    assert!(
        out.contains("no table: the sampler takes no period of 250 us"),
        "{out}"
    );
}

/// A device that has no session where the case's own should end lost its
/// account: that is no table of nothing.
#[test]
fn a_session_that_is_gone_at_its_end_is_said_and_gives_no_table() {
    let (verdicts, out) = run_profiled(sampler::Started::Started, sampler::Session::None);
    assert_eq!(verdicts, [(Some("asks"), 0)]);
    assert!(out.contains("no table: the session did not end"), "{out}");
    assert!(!out.contains(" samples"), "{out}");
}

/// A device whose profile is taken: it counts how often, and tells its fake
/// board.
struct Counting<'a> {
    link: &'a oer_hil_host_link::Link,
    built: oer_build_image_bundle::BuildChoice,
    collected: &'a core::sync::atomic::AtomicU32,
}

impl crate::dut::Device for Counting<'_> {
    fn link(&self) -> Option<&oer_hil_host_link::Link> {
        Some(self.link)
    }
    fn built(&self) -> &oer_build_image_bundle::BuildChoice {
        &self.built
    }
    fn profile(&mut self, _: &oer_hil_host_link::Boot) -> Option<crate::profile::Report> {
        None
    }
    fn collect(&mut self, _: &oer_hil_host_link::Boot) -> crate::dut::Collected {
        self.collected
            .fetch_add(1, core::sync::atomic::Ordering::SeqCst);
        crate::dut::Collected::Profiled
    }
    fn reset(&mut self) -> Result<oer_hil_host_link::Boot, String> {
        Err("the test resets nothing".to_owned())
    }
    fn power_cycle(&mut self) -> Result<oer_hil_host_link::Boot, String> {
        Err("the test cuts no power".to_owned())
    }
    fn heard(&mut self) -> &[String] {
        &[]
    }
    fn console_returned(&mut self, _: u64) -> Result<oer_hil_host_link::Boot, String> {
        Err("the test's console stays".to_owned())
    }
    fn follow_restart(&mut self, _: u64, _: Duration) -> Result<oer_hil_host_link::Boot, String> {
        Err("the test restarts nothing".to_owned())
    }
}

#[test]
fn a_wait_takes_the_profile_again_after_each_of_its_slices() {
    use core::sync::atomic::{AtomicU32, Ordering};
    let collected = AtomicU32::new(0);
    let (mut device, link) = Device::new(61);
    device.send(0, hello());
    let boot = link.boot(TIMEOUT).unwrap();
    let answer = thread::scope(|scope| {
        scope.spawn(|| {
            let request = device.expect_request();
            // One slice passes, and the wait takes the profile again; a wait
            // that does not is answered all the same, after a bounded number
            // of turns given away.
            device.unanswered();
            for _ in 0..1_000_000 {
                if collected.load(Ordering::SeqCst) == 2 {
                    break;
                }
                thread::yield_now();
            }
            device.send(request.request_id, Told(10));
        });
        let mut dut = Counting {
            link: &link,
            built: defaults(),
            collected: &collected,
        };
        crate::DeviceCx::new("dut", &mut dut, boot).request(Ask(9), TIMEOUT)
    });
    assert_eq!(answer, Ok(Told(10)));
    assert_eq!(collected.load(Ordering::SeqCst), 2);
}
