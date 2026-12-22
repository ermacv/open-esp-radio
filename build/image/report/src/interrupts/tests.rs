use super::*;

fn code() -> CodeSummary {
    CodeSummary {
        strict_functions: 1,
        strict_bytes: 40,
        by_level: vec![LevelCode {
            context: "hart 0 P1 (Hardware)".into(),
            functions: 1,
            bytes: 40,
        }],
        task_functions: 0,
        task_bytes: 0,
        task_roots: Vec::new(),
    }
}

fn stack() -> InterruptStack {
    InterruptStack {
        analysis_resources: "{}".into(),
        traps: "traps: vectored".into(),
        expression_limited_functions: 0,
        allocations: vec![
            Allocation::Allocated {
                core: 0,
                bound: Depth::Bound(1000),
                margin: Some(100),
                margin_percent: 10,
                guard: 64,
                allocated: Measured::Bytes(1164),
                source: "proven bound".into(),
            },
            Allocation::Unknown {
                core: 1,
                error: "no stack".into(),
            },
        ],
        guards: vec![
            Guard::Measured {
                core: 0,
                guard: 64,
                exception: Depth::Partial(32),
                largest: None,
                unknown: vec!["helper".into()],
            },
            Guard::Declined {
                core: 1,
                loss: "hart 1 declines its guard".into(),
            },
        ],
        level_writers: LevelWriters::NotChecked {
            problems: vec!["a writer".into()],
        },
        classes: Classes {
            entries: Vec::new(),
            misplaced: Vec::new(),
            hardware: Vec::new(),
            strict_data: vec![StrictData {
                subject: "quiet".into(),
                references: 0,
                writable: Vec::new(),
                read_only: Vec::new(),
            }],
            panics: vec![ContextPanics {
                context: "hart 0 P1 (Hardware)".into(),
                calls: vec![Call {
                    caller: "f".into(),
                    callee: "panic".into(),
                }],
            }],
        },
        handler_code: HandlerCode {
            float: Vec::new(),
            panics: Vec::new(),
            cached: Vec::new(),
        },
        code: code(),
        data: None,
        cached_paths: Vec::new(),
        panic_code_cached: Vec::new(),
        terminal_data: Vec::new(),
        harts: vec![Hart {
            core: 0,
            bound: Depth::Partial(1000),
            usable: Measured::Unknown("no range".into()),
            state: "partial".into(),
            assumptions: Vec::new(),
            drops: vec![(0x10, "csrw".into())],
            levels: vec![Level {
                label: "level 1 (Hardware)".into(),
                bound: Depth::Bound(96),
                frame: 64,
                path: vec![(32, "handler".into())],
                unresolved: vec![Unresolved {
                    reason: "indirect call".into(),
                    site: Some(0x20),
                    function: "handler".into(),
                }],
            }],
        }],
        linked: None,
    }
}

#[test]
fn the_stacks_alone_print_every_section_in_order() {
    assert_eq!(
        stack().render(),
        "analysis_resources: {}\n\
         traps: vectored\n\
         Interrupt stack allocations (bytes)\n\
         hart\tbound\tmargin\tguard\tallocated\tsize source\n\
         0\t1000\t100 (10%)\t64\t1164\tproven bound\n\
         hart 1: no stack\n\
         Interrupt guards (bytes; E includes the exception entry)\n\
         hart\tguard\tE\tlargest frame\tE + frame\tspare\tfunction\n\
         0\t64\t32 + ?\t0\t32 + ?\t32 (at most)\t—\n\
         \x20 unknown frame: helper\n\
         1\thart 1 declines its guard\n\
         levels: not checked\n\
         \x20 a writer\n\
         classes: 0 entries, 0 misplaced, 0 hardware-class breaches\n\
         strict code panics (reported only): 1 calls into the panic machinery\n\
         \x20 hart 0 P1 (Hardware): 1\n\
         \x20   f calls panic\n\
         handler code: 0 floating-point sites, 0 calls into the panic machinery, 0 functions in cached memory\n\
         strict handler code in cached memory: 1 functions, 40 bytes; by level: hart 0 P1 (Hardware): 1 functions, 40 bytes\n\
         executor task code in PSRAM: 0 functions, 0 bytes; tasks: none\n\
         panic code: 0 functions in cached memory\n\
         hardware and terminal data: 0 static references into cached memory\n\
         hart 0: 1000 + ? of no range usable bytes, partial\n\
         \x20 nesting: conditional, a level may nest in itself where a handler lowers the interrupt level:\n\
         \x20   csrw at 0x00000010\n\
         \x20 level 1 (Hardware): 96 (entry frame 64)\n\
         \x20       32 handler\n\
         \x20   unresolved indirect call at 0x00000020 in handler\n"
    );
}

#[test]
fn the_placement_and_the_linker_add_their_lines() {
    let mut stack = stack();
    stack.data = Some(DataSummary {
        references: 2,
        objects: 1,
        object_bytes: 8,
        sram_usable: 100,
        sram_placed: 60,
    });
    stack.linked = Some(Linked::default());
    let text = stack.render();
    assert!(text.contains(
        "tasks: none\ncached handler data: 2 references to 1 objects, 8 bytes\nSRAM: usable 100, placed 60, free 40 bytes\npanic code:"
    ));
    assert!(text.ends_with(
        "strict code placed by the image linker: 0 functions, 0 bytes\n\
         strict data placed by the image linker: 0 input sections, 0 bytes; 0 addresses no input section holds\n"
    ));
}

#[test]
fn the_linker_lists_what_it_placed_and_what_it_left() {
    let linked = Linked {
        functions: vec![LinkedFunction {
            name: "isr".into(),
            file: "a.o".into(),
            section: ".text.isr".into(),
            size: 12,
            section_bytes: 16,
            other_symbols: Vec::new(),
        }],
        objects: vec![LinkedObject {
            section: ".bss.x".into(),
            file: "a.o".into(),
            fill: Fill::Zero,
            section_bytes: 4,
            symbols: vec!["x".into()],
            reached_by: vec!["isr".into()],
        }],
        unplaced: vec![Unplaced {
            address: 0x9000,
            reached_by: vec!["isr".into()],
        }],
    };
    let text = linked.render();
    assert!(text.starts_with(
        "strict code placed by the image linker: 1 functions, 12 bytes\n\
         strict data placed by the image linker: 1 input sections, 4 bytes; 1 addresses no input section holds\n"
    ));
    assert!(text.contains("\nisr\ta.o\t.text.isr\t12\t16\t\n"));
    assert!(text.contains("\n.bss.x\ta.o\tzero-filled\t4\tx\tisr\n"));
    assert!(text.ends_with("(left in place)\naddress\treached by\n0x9000\tisr\n"));
    assert!(!Linked::default().render().contains("left in place"));
}

#[test]
fn a_hole_of_the_whole_image_has_no_address_in_the_text_or_the_record() {
    let mut report = stack();
    report.harts[0].levels[0].unresolved.push(Unresolved {
        reason: "facts missing".into(),
        site: None,
        function: "the image".into(),
    });
    let text = report.render();
    assert!(
        text.ends_with(
            "\x20   unresolved indirect call at 0x00000020 in handler\n\
             \x20   unresolved facts missing in the image\n"
        ),
        "{text}"
    );
    assert!(!text.contains("0x00000000"), "{text}");
    let record = serde_json::to_value(&report.harts[0].levels[0].unresolved).unwrap();
    assert_eq!(record[0]["site"], serde_json::json!(0x20));
    assert_eq!(record[1]["site"], serde_json::Value::Null);
}
