use super::*;

fn stretch(instructions: u64, at_least: bool) -> Stretch {
    Stretch {
        instructions,
        at_least,
        functions: Vec::new(),
        loops: Vec::new(),
        open: Vec::new(),
    }
}

#[test]
fn a_mask_site_prints_what_it_does_and_an_unread_rest_says_so() {
    let masks = Masks {
        sites: vec![
            MaskSite {
                address: 0x4000_0008,
                found: Masking::Mask {
                    instruction: "csrrci zero, mstatus, 8".into(),
                    does: Mask::ClearsMie,
                },
                function: "masking".into(),
            },
            MaskSite {
                address: 0x4000_0010,
                found: Masking::Unread,
                function: "long".into(),
            },
        ],
    };
    let text = masks.render();
    assert!(
        text.ends_with(
            "address\tinstruction\tdoes\tfunction\n\
             0x40000008\tcsrrci zero, mstatus, 8\tclears mstatus.MIE\tmasking\n\
             0x40000010\tlonger than 32 bits\tunknown: the rest of the function is not read\tlong\n"
        ),
        "{text}"
    );
    assert!(
        Masks { sites: Vec::new() }
            .render()
            .ends_with("function\nnone\n")
    );
}

#[test]
fn a_count_with_a_loop_or_an_open_call_is_at_least() {
    let line = |stretch: Stretch| {
        let report = Stretches {
            roots: vec![RootStretch {
                label: "T0".into(),
                function: "task".into(),
                stretch,
            }],
            masked: Vec::new(),
        }
        .render();
        report
            .lines()
            .find(|line| line.starts_with("T0 task: "))
            .map(str::to_owned)
    };
    assert_eq!(
        line(stretch(12, false)).as_deref(),
        Some("T0 task: 12 instructions")
    );
    assert_eq!(
        line(stretch(12, true)).as_deref(),
        Some("T0 task: at least 12 instructions")
    );
    assert_eq!(
        line(stretch(0, false)).as_deref(),
        Some("T0 task: no path from here ends: it does not return")
    );
}

#[test]
fn a_stretch_lists_its_largest_functions_and_loops_and_what_it_left_open() {
    let mut long = stretch(500, true);
    long.functions = (0..14)
        .map(|index| StretchFunction {
            function: format!("f{index}"),
            own: 100 - index,
            entered: 1,
        })
        .collect();
    long.loops = (0..9)
        .map(|index| StretchLoop {
            head: format!("l{index}"),
            instructions: 20 - index,
            calls: index == 0,
        })
        .collect();
    long.open = vec![
        Opening::Call { at: "site".into() },
        Opening::Recursion {
            into: "deep".into(),
        },
    ];
    let text = Stretches {
        roots: Vec::new(),
        masked: vec![
            MaskedStretch {
                address: 0x10,
                instruction: "csrrci".into(),
                function: "a".into(),
                path: MaskedPath::Stretch { stretch: long },
            },
            MaskedStretch {
                address: 0x20,
                instruction: "csrw".into(),
                function: "b".into(),
                path: MaskedPath::UnmaskedInCallee {
                    callees: vec!["c".into(), "d".into()],
                },
            },
        ],
    }
    .render();
    assert!(text.contains("0x00000010 csrrci in a: at least 500 instructions\n"));
    assert!(text.contains("       100 own, entered 1: f0\n"));
    assert!(text.contains("        89 own, entered 1: f11\n"));
    assert!(!text.contains(": f12\n"));
    assert!(text.contains("    and 2 functions more\n"));
    assert!(text.contains("    loops: 9, the 8 with the most instructions a pass:\n"));
    assert!(text.contains("    loop at l0: 20 instructions a pass, calls; bound unknown\n"));
    assert!(!text.contains("loop at l8"));
    assert!(text.contains("    call not resolved at site\n    recursion into deep\n"));
    assert!(text.ends_with("0x00000020 csrw in b: unmasked in a callee, not followed: c, d\n"));
}
