use super::*;

fn record() -> Report {
    Report::from_bytes(include_bytes!("../page/record.json")).unwrap()
}

fn analyzed(report: &mut Report) -> &mut Analyzed {
    match &mut report.analysis {
        Analysis::Analyzed(analyzed) => analyzed,
        Analysis::NotAnalyzed { .. } => panic!("the record is analysed"),
    }
}

fn panics(report: &mut Report) -> &mut crate::panics::Panics {
    analyzed(report)
        .parts
        .iter_mut()
        .find_map(|part| match part {
            Part::Panics {
                elf: CheckedElf::Runtime,
                panics,
            } => Some(panics),
            _ => None,
        })
        .unwrap()
}

fn copies(report: &mut Report) -> &mut crate::copies::Copies {
    analyzed(report)
        .parts
        .iter_mut()
        .find_map(|part| match part {
            Part::Copies { copies } => Some(copies),
            _ => None,
        })
        .unwrap()
}

#[test]
fn a_record_against_itself_is_the_same_whatever_its_times() {
    let base = record();
    let mut head = record();
    for step in &mut head.steps {
        step.took = step.took.saturating_mul(3);
    }
    let comparison = compare(&base, &head);
    assert!(comparison.same());
    assert!(comparison.steps.iter().any(|step| step.base != step.head));
    let text = comparison.render(&base, &head);
    assert!(text.ends_with("overall: same\n"), "{text}");
    assert!(text.contains("## Steps (ms; not compared)"));
}

#[test]
fn a_gate_whose_verdict_changes_is_named_with_both() {
    let base = record();
    let mut head = record();
    let gate = analyzed(&mut head).gates.first_mut().unwrap();
    gate.verdict = Verdict::Refused(crate::Finding::Failed("too deep".into()));
    let name = format!("{} {}", elf_name(gate.elf), gate.check);
    let comparison = compare(&base, &head);
    assert!(!comparison.same());
    assert_eq!(comparison.gates.len(), 1);
    let text = comparison.render(&base, &head);
    assert!(
        text.contains(&format!("{name}: passed → refused: too deep")),
        "{text}"
    );
}

#[test]
fn a_stack_s_bound_and_its_deepest_chain_are_compared() {
    let base = record();
    let mut head = record();
    let bound = head
        .memory
        .elfs
        .get_mut("runtime")
        .unwrap()
        .bounds
        .values_mut()
        .next()
        .unwrap();
    bound.bytes = bound.bytes.saturating_add(64);
    bound.complete = false;
    let comparison = compare(&base, &head);
    let [stack] = comparison.stacks.as_slice() else {
        panic!("one stack changed: {:?}", comparison.stacks.len())
    };
    let (before, after) = (stack.base.unwrap(), stack.head.unwrap());
    assert_eq!(after.0, before.0 + 64);
    assert!(before.1 && !after.1);
    assert!(comparison.chains.is_empty());

    let mut deeper = record();
    for part in &mut analyzed(&mut deeper).parts {
        if let Part::StackProfiles { profiles, .. } = part {
            for root in &mut profiles.roots {
                if let RootProfile::Read { worst, .. } = root {
                    worst.steps.truncate(1);
                }
            }
        }
    }
    let comparison = compare(&base, &deeper);
    assert!(!comparison.chains.is_empty());
    assert!(!comparison.same());
}

#[test]
fn panic_sites_that_came_and_went_are_counted() {
    let base = record();
    let mut head = record();
    let site = panics(&mut head).sites.first().cloned().unwrap();
    panics(&mut head).sites.push(site.clone());
    panics(&mut head).sites.push(crate::panics::PanicSite {
        caller: "a::new::caller".into(),
        ..site
    });
    let comparison = compare(&base, &head);
    assert_eq!(comparison.panics.gone, []);
    assert_eq!(comparison.panics.new.len(), 2);
    assert!(comparison.panics.new.iter().all(|(_, count)| *count == 1));
    let gone = compare(&head, &base);
    assert_eq!(gone.panics.new, []);
    assert_eq!(gone.panics.gone.len(), 2);
}

#[test]
fn a_copy_is_known_by_its_caller_bytes_and_file_not_its_line() {
    let mut base = record();
    let site = copies(&mut base)
        .sites
        .iter_mut()
        .find(|site| matches!(site.repeated, Repeated::Yes { .. }))
        .map(|site| {
            site.source = vec!["a/file.rs:10".into()];
            site.clone()
        })
        .unwrap();
    let mut moved = base.clone();
    for copy in &mut copies(&mut moved).sites {
        if *copy == site {
            copy.source = vec!["a/file.rs:17".into()];
        }
    }
    assert!(compare(&base, &moved).copies.is_empty());
    let mut other = base.clone();
    for copy in &mut copies(&mut other).sites {
        if *copy == site {
            copy.source = vec!["another/file.rs:10".into()];
        }
    }
    let comparison = compare(&base, &other);
    assert_eq!(comparison.copies.new.len(), 1);
    assert_eq!(comparison.copies.gone.len(), 1);
}

#[test]
fn records_of_two_images_compare_but_in_memory() {
    let base = record();
    let mut head = record();
    head.provenance.package = "another-image".into();
    let comparison = compare(&base, &head);
    assert!(comparison.memory.is_err());
    assert!(!comparison.same());
    let text = comparison.render(&base, &head);
    assert!(text.contains("## Memory\nnot compared: incompatible size provenance"));
    assert!(text.contains("## Gates\nno change"));
}

#[test]
fn an_interrupt_entry_that_moves_level_is_gone_and_new() {
    let base = record();
    let mut head = record();
    for part in &mut analyzed(&mut head).parts {
        if let Part::InterruptStack { stack } = part {
            let entry = stack.classes.entries.first_mut().unwrap();
            entry.level = entry.level.saturating_add(1);
        }
    }
    let comparison = compare(&base, &head);
    assert_eq!(comparison.interrupts.new.len(), 1);
    assert_eq!(comparison.interrupts.gone.len(), 1);
    assert!(
        comparison
            .interrupts
            .new
            .first()
            .unwrap()
            .0
            .contains("level")
    );
}

#[test]
fn the_page_has_both_columns_and_loads_nothing() {
    let base = record();
    let mut head = record();
    let gate = analyzed(&mut head).gates.first_mut().unwrap();
    gate.check = "<check & co>".into();
    let comparison = compare(&base, &head);
    let page = comparison.page(&base, &head);
    assert!(page.starts_with("<!DOCTYPE html>"));
    assert!(page.contains("<th>base</th><th>head</th>"));
    assert!(page.contains("&lt;check &amp; co&gt;"));
    assert!(page.contains("<b class=\"warn\">differs</b>"));
    for outside in ["<script", "<link", "src=", "http:", "https:"] {
        assert!(!page.contains(outside), "{outside}");
    }
    let same = compare(&base, &base).page(&base, &base);
    assert!(same.contains("same but for the times"));
}

#[test]
fn a_source_line_s_file_drops_only_a_line_number() {
    assert_eq!(file_of("a/b.rs:12"), "a/b.rs");
    assert_eq!(file_of("a/b.rs"), "a/b.rs");
    assert_eq!(file_of("a/b.rs:"), "a/b.rs:");
    assert_eq!(file_of("c:x"), "c:x");
    assert_eq!(bound_text(&(10, false)), "10 + ?");
    assert_eq!(signed(5, 3), "-2");
    assert_eq!(signed(3, 5), "+2");
}

#[test]
fn a_repeated_step_stands_beside_its_own_occurrence() {
    let mut base = record();
    let mut head = record();
    let step = |name: &str, ms: u64| crate::steps::Step {
        name: name.into(),
        took: std::time::Duration::from_millis(ms),
    };
    base.steps = vec![step("cargo", 140)];
    head.steps = vec![step("cargo", 180), step("cargo", 24_830)];
    let comparison = compare(&base, &head);
    let pairs: Vec<(Option<u64>, Option<u64>)> = comparison
        .steps
        .iter()
        .map(|step| (step.base, step.head))
        .collect();
    assert_eq!(pairs, [(Some(140), Some(180)), (None, Some(24_830))]);
    let back = compare(&head, &base);
    let pairs: Vec<(Option<u64>, Option<u64>)> = back
        .steps
        .iter()
        .map(|step| (step.base, step.head))
        .collect();
    assert_eq!(pairs, [(Some(180), Some(140)), (Some(24_830), None)]);
}

/// Each of the comparison's sections alone makes the two differ: the
/// comparison of a record with itself, one section changed at a time.
#[test]
fn any_one_section_that_differs_makes_the_whole_differ() {
    let base = record();
    let same = || {
        let comparison = compare(&base, &base);
        assert!(comparison.same());
        comparison
    };
    let came = || Came {
        new: vec![("a key".to_owned(), 1)],
        gone: Vec::new(),
    };
    let changed = |name: &str| Changed {
        name: name.to_owned(),
        base: None,
        head: Some(String::new()),
    };
    let one: [(
        &str,
        fn(&mut Comparison, &dyn Fn() -> Came, &dyn Fn(&str) -> Changed<String>),
    ); 8] = [
        ("memory", |c, _, _| {
            c.memory = Ok((crate::growth::Verdict::Report, 0, String::new()))
        }),
        ("gates", |c, _, changed| c.gates.push(changed("a gate"))),
        ("stacks", |c, _, _| {
            c.stacks.push(Changed {
                name: "a stack".to_owned(),
                base: Some((1, true)),
                head: Some((2, true)),
            });
        }),
        ("chains", |c, _, _| {
            c.chains.push(Changed {
                name: "a root".to_owned(),
                base: None,
                head: Some(Vec::new()),
            });
        }),
        ("interrupts", |c, came, _| c.interrupts = came()),
        ("panics", |c, came, _| c.panics = came()),
        ("indirect", |c, came, _| c.indirect = came()),
        ("copies", |c, came, _| c.copies = came()),
    ];
    for (section, change) in one {
        let mut comparison = same();
        change(&mut comparison, &came, &changed);
        assert!(!comparison.same(), "{section}");
        assert!(
            comparison
                .render(&base, &base)
                .ends_with("overall: differs\n"),
            "{section}"
        );
    }
    let mut gone = same();
    gone.panics = Came {
        new: Vec::new(),
        gone: vec![("a key".to_owned(), 1)],
    };
    assert!(!gone.same(), "a site that went");
    let mut unread = same();
    unread.memory = Err("not of one image".to_owned());
    assert!(!unread.same(), "memory not compared");
}
