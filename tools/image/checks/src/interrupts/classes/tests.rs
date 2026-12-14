use super::*;
use crate::interrupts::Required;
use crate::interrupts::code::{Location, tests::fixture};
use std::collections::BTreeMap;

fn entry(source: u32, level: u32, class: Class, core: u32) -> TableEntry {
    TableEntry {
        kind: oer_tools_image_stack::Kind::Routed { source, class },
        line: 16 + source,
        level,
        core,
        handler: Some(Address::new(0x4080_0000 + source * 0x10)),
    }
}

#[test]
fn an_executor_s_level_on_its_core_takes_no_hardware_handler() {
    let shared = [
        entry(1, 2, Class::Executor, 0),
        entry(2, 2, Class::Hardware, 0),
    ];
    assert_eq!(context_class(&shared, 0, 2), Class::Executor);
    assert_eq!(
        misplaced(&shared),
        ["the hardware handler of source 2 shares level 2 with core 0's executor"]
    );
    // The same level on another core, another level, an entry the build
    // leaves out: no conflict.
    let mut apart = shared;
    apart[1].core = 1;
    assert!(misplaced(&apart).is_empty());
    assert_eq!(context_class(&apart, 1, 2), Class::Hardware);
    apart[1] = entry(2, 3, Class::Hardware, 0);
    assert!(misplaced(&apart).is_empty());
    let mut absent = shared;
    absent[1].handler = None;
    assert!(misplaced(&absent).is_empty());
    let two = [
        entry(1, 2, Class::Executor, 0),
        entry(2, 2, Class::Executor, 0),
    ];
    assert_eq!(misplaced(&two).len(), 2);
    assert!(misplaced(&two)[0].contains("one of 2 executors"));
}

fn task(line: u32, level: u32, core: u32) -> TableEntry {
    TableEntry {
        kind: oer_tools_image_stack::Kind::Task,
        line,
        level,
        core,
        handler: Some(Address::new(0x4081_0000 + line * 0x10)),
    }
}

#[test]
fn a_level_task_s_level_on_its_core_holds_the_task_alone() {
    let alone = [task(34, 3, 0), entry(1, 2, Class::Executor, 0)];
    assert_eq!(context_class(&alone, 0, 3), Class::LevelTask);
    assert_eq!(context_class(&alone, 0, 2), Class::Executor);
    assert_eq!(context_class(&alone, 1, 3), Class::Hardware);
    assert!(misplaced(&alone).is_empty());
    // No entry with a source on the task's level of its core: a hardware
    // handler or an executor.
    for class in [Class::Hardware, Class::Executor] {
        let shared = [task(34, 3, 0), entry(2, 3, class, 0)];
        assert_eq!(context_class(&shared, 0, 3), Class::LevelTask);
        assert_eq!(
            misplaced(&shared),
            ["source 2 shares level 3 with core 0's level task"],
            "{class}"
        );
    }
    let two = [task(34, 3, 0), task(35, 3, 0)];
    assert_eq!(
        misplaced(&two),
        [
            "the level task of line 34 is one of 2 level tasks of level 3 on core 0",
            "the level task of line 35 is one of 2 level tasks of level 3 on core 0"
        ]
    );
    // Another core, another level, a task the build leaves out: no
    // conflict.
    let apart = [
        task(34, 3, 0),
        task(34, 3, 1),
        entry(2, 3, Class::Hardware, 1),
    ];
    assert_eq!(misplaced(&apart).len(), 1, "core 1's task and handler");
    let apart = [
        task(34, 3, 0),
        task(34, 3, 1),
        entry(2, 4, Class::Hardware, 0),
    ];
    assert!(misplaced(&apart).is_empty());
    let mut absent = two;
    absent[1].handler = None;
    assert!(misplaced(&absent).is_empty());
}

#[test]
fn a_level_task_s_code_is_strict_up_to_its_poll_as_an_executor_s() {
    assert!(strict_throughout(Some(Class::Hardware)));
    assert!(!strict_throughout(Some(Class::LevelTask)));
    assert!(!strict_throughout(Some(Class::Executor)));
    assert!(!strict_throughout(None));
    assert!(polls_tasks(Some(Class::LevelTask)) && polls_tasks(Some(Class::Executor)));
    assert!(!polls_tasks(Some(Class::Hardware)) && !polls_tasks(None));
    let (stacks, _, _) = fixture(Location::Sram, Location::Psram, 3, Class::LevelTask);
    let context = &stacks.code_placement.contexts[0];
    assert_eq!(context.class, Some(Class::LevelTask));
    assert_eq!(context.to_string(), "hart 0 P3 (level task)");
    // Beyond its poll the task's code is task code, in PSRAM here; the
    // entry up to the poll is strict.
    assert!(!context.tasks.is_empty());
    assert!(!context.strict.is_empty());
}

#[test]
fn a_misplaced_class_fails_every_policy() {
    let (mut stacks, _, _) = fixture(Location::Sram, Location::Psram, 2, Class::Executor);
    stacks.table.push(entry(2, 2, Class::Hardware, 0));
    stacks.misplaced = misplaced(&stacks.table);
    for required in [Required::Product, Required::Diagnostic] {
        let error = stacks.check(required).unwrap_err().to_string();
        assert!(
            error.contains("shares level 2 with core 0's executor"),
            "{error}"
        );
    }
    assert!(stacks.render().contains("1 misplaced"));
}

#[test]
fn hardware_code_neither_polls_tasks_nor_calls_wakers_and_its_data_is_reported() {
    // The fixture's dequeue polls its task: on a hardware level that is a
    // breach, wherever the code lies.
    let (mut stacks, shared, _) = fixture(Location::Sram, Location::Sram, 3, Class::Hardware);
    let memory = &stacks.contract.memory;
    let root = memory.sram.origin() + 0x1000;
    let dequeue = root + 0x40;
    let context = &stacks.code_placement.contexts[0];
    assert_eq!(context.to_string(), "hart 0 P3 (hardware)");
    let mut analysis = Analysis {
        traps: Default::default(),
        functions: BTreeMap::new(),
        code: Vec::new(),
        summaries: BTreeSet::new(),
    };
    let mut dequeue_facts = crate::interrupts::placement::tests::facts(
        Address::new(dequeue),
        oer_tools_analysis_riscv_decode::Offset::new(32),
    );
    dequeue_facts.transfers = vec![oer_tools_image_stack::Transfer {
        site: Address::new(dequeue),
        target: Some(Address::new(shared)),
        kind: oer_tools_image_stack::TransferKind::Call,
        source: None,
        table: None,
        load: None,
    }];
    analysis
        .functions
        .insert(Address::new(dequeue), dequeue_facts);
    let mut resolutions = Resolutions::new();
    resolutions.add_task_poll(Address::new(dequeue));
    let reached = BTreeSet::from([Address::new(dequeue)]);
    let found = hardware_code(
        "hart 0 P3 (hardware)",
        &analysis,
        &reached,
        &resolutions,
        &BTreeSet::new(),
    );
    assert_eq!(
        found
            .iter()
            .map(|finding| finding.breach)
            .collect::<Vec<_>>(),
        [Breach::TaskPoll]
    );
    // Code the context does not reach is not its breach.
    let other = hardware_code(
        "other",
        &analysis,
        &BTreeSet::from([root].map(Address::new)),
        &resolutions,
        &BTreeSet::new(),
    );
    assert!(other.is_empty());
    // A site that may reach a function of the waker vtable, by any fact,
    // calls a waker; one whose targets are none of them does not.
    let mut wakers = Resolutions::new();
    wakers.add(
        Address::new(dequeue),
        oer_tools_image_stack::Fact::Classes,
        [shared].map(Address::new),
    );
    let found = hardware_code(
        "waker",
        &analysis,
        &reached,
        &wakers,
        &BTreeSet::from([Address::new(shared)]),
    );
    assert_eq!(found[0].breach, Breach::WakerCall);
    let found = hardware_code(
        "waker",
        &analysis,
        &reached,
        &wakers,
        &BTreeSet::from([Address::new(root)]),
    );
    assert!(found.is_empty());
    // A site that may reach a waker function and another one still calls a
    // waker.
    let mut mixed = Resolutions::new();
    mixed.add(
        Address::new(dequeue),
        oer_tools_image_stack::Fact::Classes,
        [shared, root].map(Address::new),
    );
    let found = hardware_code(
        "waker",
        &analysis,
        &reached,
        &mixed,
        &BTreeSet::from([Address::new(shared)]),
    );
    assert_eq!(found[0].breach, Breach::WakerCall);

    // Cached data is reported, never failed.
    stacks.strict_data = vec![CachedData {
        subject: "hart 0 P3 (hardware)".into(),
        references: 3,
        writable: BTreeSet::from(["WRITER".to_owned()]),
        read_only: BTreeSet::from([".Lanon.1".to_owned(), ".Lswitch.table.X".to_owned()]),
    }];
    stacks.check(Required::Product).unwrap();
    let report = stacks.render();
    assert!(
        report.contains(
            "strict cached data of hart 0 P3 (hardware) (reported only): 3 references, 1 \
             writable objects, 2 read-only objects\n    writable: WRITER\n    read-only: \
             .Lanon.1, .Lswitch.table.X\n"
        ),
        "{report}"
    );

    stacks.hardware = hardware_code(
        "hart 0 P3 (hardware)",
        &analysis,
        &reached,
        &resolutions,
        &BTreeSet::new(),
    );
    let error = stacks.check(Required::Product).unwrap_err().to_string();
    assert!(
        error.contains("hardware code of hart 0 P3 (hardware) polls tasks"),
        "{error}"
    );
    let warnings = stacks.check(Required::Diagnostic).unwrap();
    assert!(
        warnings.iter().any(|warning| warning
            == "hart 0 P3 (hardware): 1 breaches of the hardware class (diagnostic image, \
                reported only); see interrupt-stack.txt"),
        "{warnings:?}"
    );
}

#[test]
fn a_hardware_handler_reads_no_cached_memory_and_polls_no_task() {
    let (stacks, _, _) = fixture(Location::Sram, Location::Psram, 1, Class::Hardware);
    let error = stacks.check(Required::Product).unwrap_err().to_string();
    assert!(error.contains("from cached memory"), "{error}");
    let (mut stacks, shared, _) = fixture(Location::Sram, Location::Sram, 1, Class::Hardware);
    stacks.hardware = vec![Finding {
        subject: "hart 0 P1 (hardware)".into(),
        function: Address::new(shared),
        site: Address::new(shared),
        breach: Breach::TaskPoll,
    }];
    let error = stacks.check(Required::Product).unwrap_err().to_string();
    assert!(error.contains("polls tasks"), "{error}");
}
