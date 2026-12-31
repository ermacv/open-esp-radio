use super::*;
use crate::copies::{Code, Copies, Function};
use crate::futures::{Future, Futures, Kind as FutureKind, Wait};
use crate::generics::Generics;
use crate::stack::{Frame, Frames};
use crate::{CheckedElf, Finding, Gate, Pass};

fn empty() -> Report {
    let mut report =
        Report::from_bytes(include_bytes!("../page/record.json")).expect("a whole record");
    report.analysis = Analyzed::default();
    report
}

fn gate(check: &str, verdict: Verdict) -> Gate {
    Gate {
        elf: CheckedElf::Runtime,
        check: check.into(),
        verdict,
    }
}

fn says(kind: &Kind) -> Vec<&str> {
    kind.rows.iter().map(|row| row.says.as_str()).collect()
}

fn frames(bytes: &[u64]) -> Part {
    let frame = |bytes: &u64| Frame {
        function: format!("frame_{bytes}"),
        bytes: *bytes,
        excepted: false,
    };
    Part::Frames {
        elf: CheckedElf::Runtime,
        frames: Frames {
            limit: 4_096,
            recorded: bytes.len(),
            listed: bytes.iter().map(frame).collect(),
            exceptions: Vec::new(),
            errors: Vec::new(),
        },
    }
}

fn site(bytes: Option<u32>, root: Option<&str>, repeated: Repeated) -> CopySite {
    CopySite {
        site: 0,
        returns: None,
        entry: "memcpy".into(),
        caller: Code {
            name: "a::moves".into(),
            address: 0,
            size: 8,
        },
        bytes,
        source: vec![format!("a.rs:{}", bytes.unwrap_or(0))],
        roots: root.map(Into::into).into_iter().collect(),
        repeated,
        hot: None,
    }
}

fn copies(sites: Vec<CopySite>) -> Part {
    Part::Copies {
        copies: Copies {
            entries: Vec::new(),
            roots: None,
            limit: 512,
            sites,
            paths: Vec::new(),
        },
    }
}

#[test]
fn what_is_refused_stands_first_and_a_passed_gate_nowhere() {
    let mut report = empty();
    let why = || Finding::Failed("too deep".into());
    report.analysis.gates = vec![
        gate("frames", Verdict::Passed(Pass::Holds)),
        gate("copies", Verdict::ReportOnly(why())),
        gate("stack", Verdict::Refused(why())),
    ];
    let [to_mend, ..] = of(&report);
    assert_eq!(
        says(&to_mend),
        [
            "The stack check of the runtime refuses the image: too deep",
            "The copies check of the runtime is not held, and is reported only: too deep",
        ]
    );
    assert_eq!(to_mend.rows[0].state, State::Bad);
}

/// A panic above its budget is told by its function in the place of the check that refuses it; one
/// that the image states is not to be mended.
#[test]
fn a_panic_above_its_budget_is_told_by_its_function_once() {
    use crate::panics::PanicRoot;
    let mut report = empty();
    let budgeted = |name: &str, sites, budget| Budgeted {
        name: name.into(),
        sites,
        budget,
    };
    let site = |site, class: &str, caller: &str, root: &str| PanicSite {
        class: class.into(),
        caller: caller.into(),
        site,
        entry: "core::panicking::panic_fmt".into(),
        roots: vec![root.into()],
    };
    let root = |label: &str, hardware| PanicRoot {
        label: label.into(),
        hardware,
        by_layer: Vec::new(),
    };
    report.analysis.gates = vec![gate(
        "panics",
        Verdict::Refused(Finding::Failed("over".into())),
    )];
    report.analysis.parts = vec![Part::Panics {
        elf: CheckedElf::Runtime,
        panics: Panics {
            layers: vec![
                budgeted("hal", 2, 0),
                budgeted("firmware", 1, 1),
                budgeted("soc", 1, 1),
            ],
            hardware: budgeted("hardware", 1, 0),
            warnings: Vec::new(),
            roots: vec![root("T1", false), root("hart0-P2", true)],
            sites: vec![
                site(1, "hal", "a::pump", "T1"),
                site(2, "hal", "a::pump", "T1"),
                site(3, "firmware", "probe::fails", "T1"),
                site(4, "soc", "b::handler", "hart0-P2"),
            ],
        },
    }];
    report.analysis.warnings = vec!["a hole".into()];
    let [to_mend, ..] = of(&report);
    let functions: Vec<_> = to_mend
        .rows
        .iter()
        .map(|row| row.function.as_deref())
        .collect();
    assert_eq!(functions, [Some("a::pump"), Some("b::handler"), None]);
    assert_eq!(
        says(&to_mend),
        [
            "2 calls that panic, of core::panicking::panic_fmt, in the runtime",
            "1 call that panics, of core::panicking::panic_fmt, in the runtime",
            "a hole"
        ]
    );
}

/// Nine tenths of a limit is near it, a hair less is not and is among the dearest; what is over it
/// stands first.
#[test]
fn what_stands_at_nine_tenths_of_its_limit_is_near_it() {
    let mut report = empty();
    report.analysis.parts = vec![
        frames(&[3_840, 3_687, 3_686]),
        copies(vec![
            site(Some(461), Some("T1"), Repeated::No),
            site(Some(460), Some("T1"), Repeated::No),
            // No root reaches it: the limit is not for it.
            site(Some(500), None, Repeated::No),
            site(Some(513), Some("T1"), Repeated::No),
            site(None, Some("T1"), Repeated::No),
        ]),
    ];
    let [_, near_limit, dearest] = of(&report);
    assert_eq!(
        says(&near_limit),
        [
            "A copy of 513 octets, 100 % of the 512 that one may have",
            "A frame of 3\u{202f}840 octets, 93 % of the 4\u{202f}096 that one may have",
            "A frame of 3\u{202f}687 octets, 90 % of the 4\u{202f}096 that one may have",
            "A copy of 461 octets, 90 % of the 512 that one may have",
            "1 copy of a size that the analysis does not know: none of them is held against the 512",
        ]
    );
    assert_eq!(near_limit.rows[0].source, ["a.rs:513"]);
    assert_eq!(says(&dearest), ["A frame of 3\u{202f}686 octets"]);
}

/// Of a sort the three largest stand, the first of each sort before the second of any.
#[test]
fn the_dearest_are_three_of_each_sort_in_turn() {
    let mut report = empty();
    let future = |own| Future {
        name: "a::waits".into(),
        kind: FutureKind::AsyncFn,
        bytes: 900,
        holder: None,
        child: 0,
        waits: vec![Wait {
            number: 3,
            source: None,
            own,
            unseen: 0,
            members: Vec::new(),
        }],
    };
    report.analysis.parts = vec![
        frames(&[1_400, 1_300, 1_200, 1_100]),
        Part::Futures {
            futures: Futures {
                own_limit: 512,
                futures: vec![future(0), future(400)],
                values: Vec::new(),
            },
        },
        Part::Generics {
            generics: Generics::of([("a::b::<u8>", 90), ("a::b::<u16>", 80)]),
        },
    ];
    let [.., dearest] = of(&report);
    assert_eq!(
        says(&dearest),
        [
            "A frame of 1\u{202f}400 octets",
            "A future that holds 400 octets of its own across a wait, 900 in all",
            "170 octets of code in 2 instances of a function",
            "A frame of 1\u{202f}300 octets",
            "A frame of 1\u{202f}200 octets",
        ]
    );
}

/// A copy costs where a level's task repeats it, and nowhere else.
#[test]
fn a_copy_is_dear_where_a_levels_task_repeats_it() {
    let whole = Report::from_bytes(include_bytes!("../page/record.json")).expect("a whole record");
    let mut stack = whole
        .analysis
        .parts
        .into_iter()
        .find(|part| matches!(part, Part::InterruptStack { .. }))
        .expect("its interrupt stack");
    if let Part::InterruptStack { stack } = &mut stack {
        stack.data = None;
        let mut entry = stack.classes.entries.remove(0);
        entry.class = "level task".into();
        (entry.core, entry.level) = (0, 2);
        stack.classes.entries = vec![entry];
    }
    let repeats = || Repeated::Yes {
        function: Function {
            name: "a::turn".into(),
            address: 0,
        },
        head: 0,
        calls: 1,
    };
    let mut report = empty();
    report.analysis.parts = vec![
        stack,
        copies(vec![
            site(Some(336), Some("hart0-P2"), repeats()),
            site(Some(400), Some("T1"), repeats()),
            site(Some(410), Some("hart0-P2"), Repeated::No),
        ]),
    ];
    let [.., dearest] = of(&report);
    assert_eq!(
        says(&dearest),
        ["A copy of 336 octets in a loop of a level's task"]
    );
}

#[test]
fn a_kind_without_a_row_says_so_on_the_page() {
    let page = crate::page::render(&empty());
    for none in [
        "Nothing to mend",
        "Nothing stands at nine tenths",
        "names no copy",
    ] {
        assert!(page.contains(none), "{none}");
    }
}
