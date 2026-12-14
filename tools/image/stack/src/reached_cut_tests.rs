//! A linked call graph: root -> poll -> task -> PHY, with a helper
//! called independently by both root and task.
use super::*;

fn fixture() -> Analysis {
    analyze(
        &built(
            TEXT,
            &[
                Symbol {
                    name: "root",
                    frame: Some(0),
                    words: vec![call(TEXT, TEXT + 12), call(TEXT + 4, TEXT + 32), RET],
                },
                Symbol {
                    name: "dequeue",
                    frame: Some(0),
                    words: vec![0x0007_80e7, RET],
                },
                Symbol {
                    name: "task",
                    frame: Some(0),
                    words: vec![call(TEXT + 20, TEXT + 36), call(TEXT + 24, TEXT + 32), RET],
                },
                Symbol {
                    name: "shared",
                    frame: Some(0),
                    words: vec![RET],
                },
                Symbol {
                    name: "phy",
                    frame: Some(0),
                    words: vec![RET],
                },
            ],
            &Rodata {
                words: &[],
                relocated: &[],
                objects: &[],
            },
        ),
        &[],
        &[],
    )
    .unwrap()
}

#[test]
fn first_discovery_witnesses_use_only_traversed_edges_and_do_not_cross_a_hole() {
    let analysis = fixture();
    let mut resolutions = Resolutions::new();
    // The direct shared edge takes precedence over this supplemental target.
    resolutions.add(at(TEXT + 4), Fact::FieldType, [TEXT + 20].map(at));
    let partial = analysis.bound_with(at(TEXT), &resolutions).unwrap();
    assert_eq!(partial.witness(at(TEXT + 20)), None);
    assert_eq!(partial.witness(at(TEXT + 36)), None);
    assert_eq!(
        partial.reached,
        BTreeSet::from([TEXT, TEXT + 12, TEXT + 32].map(at))
    );
    resolutions.add(at(TEXT + 12), Fact::FieldType, [TEXT + 20].map(at));
    let complete = analysis.bound_with(at(TEXT), &resolutions).unwrap();
    assert_eq!(complete.witness(at(TEXT + 36)).unwrap().len(), 3);
    assert_eq!(complete.witness(at(TEXT + 32)).unwrap().len(), 3); // first discovery through task
    assert_eq!(complete.path, vec![(at(TEXT), Offset::new(0))]); // equal-depth branches do not replace the critical path
    for &target in &complete.reached {
        let mut caller = TEXT;
        for (callee, parent) in complete.witness(target).unwrap() {
            assert_eq!(parent.caller, at(caller));
            let transfer = analysis.functions[&at(caller)]
                .transfers
                .iter()
                .find(|transfer| transfer.site == parent.site)
                .unwrap();
            match transfer.target {
                Some(direct) => assert_eq!(callee, direct),
                None => assert!(
                    resolutions
                        .get(parent.site)
                        .unwrap()
                        .targets
                        .contains(&callee)
                ),
            }
            caller = callee.get();
        }
        assert_eq!(at(caller), target);
    }
    let clone = complete.clone();
    assert!(std::sync::Arc::ptr_eq(
        &complete.predecessors,
        &clone.predecessors
    ));
}

#[test]
fn task_poll_cut_keeps_the_dequeue_owner_and_independent_strict_paths() {
    let analysis = fixture();
    let mut resolutions = Resolutions::new();
    resolutions.add(at(TEXT + 12), Fact::FieldType, [TEXT + 20].map(at));
    resolutions.add_task_poll(at(TEXT + 12));
    resolutions.add(at(TEXT + 24), Fact::FieldType, [TEXT + 36].map(at));
    let cut = task_poll_sites(&resolutions);
    assert_eq!(cut, BTreeSet::from([TEXT + 12].map(at)));
    let full = analysis.bound_with(at(TEXT), &resolutions).unwrap().reached;
    assert_eq!(
        full,
        BTreeSet::from([TEXT, TEXT + 12, TEXT + 20, TEXT + 32, TEXT + 36].map(at))
    );
    assert_eq!(
        analysis
            .reached_cut(at(TEXT), &resolutions, &BTreeSet::new())
            .unwrap(),
        full
    );
    let strict = analysis.reached_cut(at(TEXT), &resolutions, &cut).unwrap();
    assert_eq!(strict, BTreeSet::from([TEXT, TEXT + 12, TEXT + 32].map(at)));
    assert_eq!(
        full.difference(&strict).copied().collect::<BTreeSet<_>>(),
        BTreeSet::from([TEXT + 20, TEXT + 36].map(at))
    );
    // A supplied direct edge still wins over supplemental resolutions;
    // the generic cut API can also stop that direct transfer.
    assert_eq!(
        analysis
            .reached_cut(at(TEXT), &resolutions, &BTreeSet::from([at(TEXT)]))
            .unwrap(),
        BTreeSet::from([TEXT, TEXT + 32].map(at))
    );
}

#[test]
fn unrelated_facts_are_not_cuts() {
    let analysis = fixture();
    let mut resolutions = Resolutions::new();
    resolutions.add(at(TEXT + 12), Fact::FieldType, [TEXT + 20].map(at));
    resolutions.add(at(TEXT + 24), Fact::FieldType, [TEXT + 36].map(at));
    resolutions.add(at(TEXT + 32), Fact::Classes, [TEXT + 36].map(at));
    assert!(task_poll_sites(&resolutions).is_empty());
    assert_eq!(
        analysis
            .reached_cut(at(TEXT), &resolutions, &task_poll_sites(&resolutions))
            .unwrap(),
        analysis.bound_with(at(TEXT), &resolutions).unwrap().reached
    );
    assert!(
        analysis
            .reached_cut(at(0), &resolutions, &BTreeSet::new())
            .is_err()
    );
}
