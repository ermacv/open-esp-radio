use super::*;

fn function(name: &str, code: &str, named: &str, tokens: &[u64]) -> Function {
    Function {
        member: "a.o".into(),
        symbol: oer_analysis_elf::SymbolIndex::new(1),
        name: name.into(),
        code: code.into(),
        named: named.into(),
        size: oer_portable_values_address_space::Offset::new(
            u32::try_from(2 * tokens.len()).unwrap(),
        ),
        tokens: tokens.to_vec(),
        calls: vec![],
    }
}

#[test]
fn functions_are_classified_by_their_pair() {
    let old = [
        function("same", "c1", "n1", &[1, 2]),
        function("callees", "c2", "n2", &[3]),
        function("old_name", "c3", "n3", &[4, 5]),
        function("edited", "c4", "n4", &[6, 7, 8, 9]),
        function("gone", "peer", "n5", &[10, 11, 12, 13]),
    ];
    let new = [
        function("same", "c1", "n1", &[1, 2]),
        function("callees", "c2", "n2b", &[3]),
        function("new_name", "c3", "n3b", &[4, 5]),
        function("edited", "c4b", "n4b", &[6, 7, 8, 0]),
        function("successor", "c6", "n6", &[10, 11, 12, 14]),
    ];
    let entries = compare(&old, &new);
    let status = |name: &str| &entries.iter().find(|e| e.name == name).unwrap().status;
    assert_eq!(status("same"), &Status::Unchanged);
    assert_eq!(status("callees"), &Status::ReferencesRenamed);
    assert_eq!(
        status("old_name"),
        &Status::Renamed {
            new: "new_name".into()
        }
    );
    assert_eq!(status("edited"), &Status::Changed { similarity: 0.75 });
    // No rival: the successor dominates, and is no new function.
    assert_eq!(
        status("gone"),
        &Status::RenamedChanged {
            new: "successor".into(),
            similarity: 0.75
        }
    );
    assert!(entries.iter().all(|e| e.name != "successor"), "{entries:?}");
}

fn member(member: &str, name: &str, code: &str, tokens: &[u64]) -> Function {
    Function {
        member: member.into(),
        ..function(name, code, code, tokens)
    }
}

fn statuses(entries: &[Entry]) -> Vec<(&str, &str, &Status)> {
    entries
        .iter()
        .map(|entry| (entry.member.as_str(), entry.name.as_str(), &entry.status))
        .collect()
}

fn candidates(functions: &[(&str, &str)]) -> Vec<Candidate> {
    functions
        .iter()
        .map(|(member, name)| Candidate {
            member: (*member).into(),
            name: (*name).into(),
        })
        .collect()
}

#[test]
fn a_changed_function_among_several_of_its_name_in_other_members_is_ambiguous() {
    let old = [member("z.o", "f", "c0", &[1, 2, 3, 4])];
    let new = [
        member("a.o", "f", "c1", &[1, 2, 9, 9]),
        member("b.o", "f", "c2", &[1, 2, 3, 9]),
        member("c.o", "f", "c3", &[9, 9, 9, 9]),
    ];
    let back = Status::AddedAmbiguous {
        candidates: candidates(&[("z.o", "f")]),
    };
    assert_eq!(
        statuses(&compare(&old, &new)),
        [
            (
                "z.o",
                "f",
                &Status::Ambiguous {
                    candidates: candidates(&[("a.o", "f"), ("b.o", "f"), ("c.o", "f")])
                }
            ),
            ("a.o", "f", &back),
            ("b.o", "f", &back),
            ("c.o", "f", &back),
        ]
    );
}

#[test]
fn a_function_among_several_of_its_name_pairs_with_the_one_of_its_member() {
    // The namesake in its own member pairs, though another member's is
    // more alike: the member is the name's scope.
    let old = [member("a.o", "f", "c0", &[1, 2, 3, 4])];
    let new = [
        member("a.o", "f", "c1", &[1, 2, 9, 9]),
        member("b.o", "f", "c2", &[1, 2, 3, 9]),
    ];
    assert_eq!(
        statuses(&compare(&old, &new)),
        [
            ("a.o", "f", &Status::Changed { similarity: 0.5 }),
            ("b.o", "f", &Status::Added),
        ]
    );
}

#[test]
fn two_same_named_statics_in_two_members_pair_by_member_and_stay_two() {
    // Every old one is as alike every new one: only the member tells them
    // apart.
    let old = [
        member("a.o", "s", "c0", &[1, 2, 3, 4]),
        member("b.o", "s", "c1", &[1, 2, 3, 5]),
    ];
    let new = [
        member("a.o", "s", "c2", &[1, 2, 3, 6]),
        member("b.o", "s", "c3", &[1, 2, 3, 7]),
    ];
    let changed = Status::Changed { similarity: 0.75 };
    assert_eq!(
        statuses(&compare(&old, &new)),
        [("a.o", "s", &changed), ("b.o", "s", &changed)]
    );
}

#[test]
fn a_removed_function_is_the_new_name_of_a_successor_that_dominates() {
    let gone = member("a.o", "gone", "c0", &[1, 2, 3, 4, 5, 6]);
    let new = [
        member("a.o", "far", "c1", &[1, 2, 9, 9, 9, 9]),
        member("a.o", "near", "c2", &[1, 2, 3, 4, 5, 9]),
        member("a.o", "other", "c3", &[7, 7, 7, 7, 7, 7]),
    ];
    assert_eq!(
        statuses(&compare(std::slice::from_ref(&gone), &new)),
        [
            (
                "a.o",
                "gone",
                &Status::RenamedChanged {
                    new: "near".into(),
                    similarity: 0.833_333
                }
            ),
            ("a.o", "far", &Status::Added),
            ("a.o", "other", &Status::Added),
        ]
    );
}

#[test]
fn two_equally_similar_successors_are_the_candidates_of_an_ambiguous_function() {
    let gone = member("a.o", "gone", "c0", &[1, 2, 3, 4, 5, 6]);
    let new = [
        member("a.o", "first", "c1", &[1, 2, 3, 4, 5, 9]),
        member("a.o", "second", "c2", &[1, 2, 3, 4, 5, 8]),
    ];
    let back = Status::AddedAmbiguous {
        candidates: candidates(&[("a.o", "gone")]),
    };
    assert_eq!(
        statuses(&compare(std::slice::from_ref(&gone), &new)),
        [
            (
                "a.o",
                "gone",
                &Status::Ambiguous {
                    candidates: candidates(&[("a.o", "first"), ("a.o", "second")])
                }
            ),
            ("a.o", "first", &back),
            ("a.o", "second", &back),
        ]
    );
}

#[test]
fn a_function_with_no_candidate_is_removed() {
    let gone = member("a.o", "gone", "c0", &[1, 2, 3, 4, 5, 6]);
    assert_eq!(
        statuses(&compare(std::slice::from_ref(&gone), &[])),
        [("a.o", "gone", &Status::Removed)]
    );
    // A new function paired with an old one is no candidate.
    let old = [gone, member("a.o", "kept", "c9", &[1, 2, 3, 4, 5, 7])];
    let new = [member("b.o", "kept", "c9", &[1, 2, 3, 4, 5, 7])];
    assert_eq!(
        statuses(&compare(&old, &new)),
        [
            ("a.o", "gone", &Status::Removed),
            ("a.o", "kept", &Status::Unchanged)
        ]
    );
}

#[test]
fn two_functions_of_one_name_and_member_each_find_their_own_successor() {
    // Two static functions of one name that a partial link put in one member.
    let old = [
        member("a.o", "init", "c0", &[1, 2, 3, 4, 5, 6]),
        member("a.o", "init", "c1", &[11, 12, 13, 14, 15, 16]),
    ];
    let new = [
        member("a.o", "near_first", "c2", &[1, 2, 3, 4, 5, 9]),
        member("a.o", "near_second", "c3", &[11, 12, 13, 14, 15, 19]),
    ];
    let successors: Vec<_> = compare(&old, &new)
        .into_iter()
        .filter_map(|entry| match entry.status {
            Status::RenamedChanged { new, .. } => Some(new),
            _ => None,
        })
        .collect();
    assert_eq!(successors, ["near_first", "near_second"]);
}

#[test]
fn a_renamed_function_is_one_whose_code_stands_under_a_name_the_old_revision_lacks() {
    let old = [
        member("a.o", "one", "same", &[1, 2]),
        member("a.o", "two", "same", &[1, 2]),
    ];
    // The code stands under `two` too, which is an old name: `one` is renamed
    // to the name that is new, and `two` is unchanged.
    let new = [
        member("a.o", "two", "same", &[1, 2]),
        member("a.o", "three", "same", &[1, 2]),
    ];
    assert_eq!(
        statuses(&compare(&old, &new)),
        [
            (
                "a.o",
                "one",
                &Status::Renamed {
                    new: "three".into()
                }
            ),
            ("a.o", "two", &Status::Unchanged),
        ]
    );
}

#[test]
fn the_summary_counts_each_status_that_occurs_in_the_order_of_its_name() {
    let old = [
        function("same", "c1", "n1", &[1, 2]),
        function("callees", "c2", "n2", &[3]),
        function("old_name", "c3", "n3", &[4, 5]),
        function("edited", "c4", "n4", &[6, 7, 8, 9]),
        function("gone", "peer", "n5", &[10, 11, 12, 13]),
        function("also_same", "c7", "n7", &[1]),
    ];
    let new = [
        function("same", "c1", "n1", &[1, 2]),
        function("callees", "c2", "n2b", &[3]),
        function("new_name", "c3", "n3b", &[4, 5]),
        function("edited", "c4b", "n4b", &[6, 7, 8, 0]),
        function("successor", "c6", "n6", &[10, 11, 12, 14]),
        function("also_same", "c7", "n7", &[1]),
    ];
    assert_eq!(
        summary(&compare(&old, &new)),
        "changed=1 references-renamed=1 renamed=1 renamed-changed=1 unchanged=2"
    );
    assert_eq!(summary(&compare(&old[..1], &new[..1])), "unchanged=1");
    assert_eq!(summary(&compare(&[], &[])), "");
}

/// Whether `status` pairs its old function with a new one.
fn paired(status: &Status) -> bool {
    matches!(
        status,
        Status::Unchanged
            | Status::ReferencesRenamed
            | Status::Renamed { .. }
            | Status::Changed { .. }
            | Status::RenamedChanged { .. }
    )
}

#[test]
fn a_new_function_whose_name_the_old_revision_has_is_reported() {
    // A second `f` arrives in another member beside the unchanged one.
    let old = [member("a.o", "f", "c0", &[1, 2, 3, 4])];
    let new = [
        member("a.o", "f", "c0", &[1, 2, 3, 4]),
        member("b.o", "f", "c1", &[5, 6, 7, 8]),
    ];
    let entries = compare(&old, &new);
    assert!(
        statuses(&entries).contains(&("b.o", "f", &Status::Added)),
        "{entries:?}"
    );
}

#[test]
fn every_old_function_has_an_entry_and_every_new_one_no_pair_holds() {
    // Paired, removed, ambiguous with two candidates; the new revision's
    // unpaired functions each once.
    let old = [
        member("a.o", "kept", "c0", &[1, 2, 3, 4]),
        member("a.o", "gone", "c1", &[20, 21, 22, 23]),
        member("a.o", "f", "c2", &[5, 6, 7, 8]),
    ];
    let new = [
        member("a.o", "kept", "c0", &[1, 2, 3, 4]),
        member("b.o", "f", "c3", &[5, 6, 7, 9]),
        member("c.o", "f", "c4", &[5, 6, 7, 10]),
    ];
    let entries = compare(&old, &new);
    assert_eq!(
        statuses(&entries),
        [
            ("a.o", "kept", &Status::Unchanged),
            ("a.o", "gone", &Status::Removed),
            (
                "a.o",
                "f",
                &Status::Ambiguous {
                    candidates: candidates(&[("b.o", "f"), ("c.o", "f")])
                }
            ),
            (
                "b.o",
                "f",
                &Status::AddedAmbiguous {
                    candidates: candidates(&[("a.o", "f")])
                }
            ),
            (
                "c.o",
                "f",
                &Status::AddedAmbiguous {
                    candidates: candidates(&[("a.o", "f")])
                }
            ),
        ]
    );
}

#[test]
fn one_new_function_is_the_counterpart_of_one_old_function_at_most() {
    // Two old functions of one name, one new function of it.
    let old = [
        member("a.o", "f", "c0", &[1, 2, 3, 4]),
        member("b.o", "f", "c1", &[1, 2, 3, 5]),
    ];
    let new = [member("c.o", "f", "c2", &[1, 2, 3, 6])];
    let entries = compare(&old, &new);
    let pairs = entries.iter().filter(|entry| paired(&entry.status)).count();
    assert!(pairs <= 1, "{entries:?}");
}

#[test]
fn one_new_function_of_an_old_code_is_the_new_name_of_one_old_function_at_most() {
    // Two old functions of one code under names the new revision lacks, one
    // new function of that code.
    let old = [
        member("a.o", "one", "same", &[1, 2]),
        member("a.o", "two", "same", &[1, 2]),
    ];
    let new = [member("a.o", "three", "same", &[1, 2])];
    let entries = compare(&old, &new);
    let pairs = entries.iter().filter(|entry| paired(&entry.status)).count();
    assert!(pairs <= 1, "{entries:?}");
}

#[test]
fn a_tie_of_similarity_is_never_settled_by_choice() {
    // Two new functions of the old one's name, each as similar to it.
    let old = [member("b.o", "f", "c0", &[1, 2, 3, 4])];
    let new = [
        member("a.o", "f", "c1", &[1, 2, 3, 9]),
        member("c.o", "f", "c2", &[1, 2, 3, 8]),
    ];
    let entries = compare(&old, &new);
    assert!(!paired(&entries[0].status), "{entries:?}");
    for wanted in ["a.o", "c.o"] {
        assert!(
            statuses(&entries)
                .iter()
                .any(|(member, name, _)| (*member, *name) == (wanted, "f")),
            "{entries:?}"
        );
    }
}

#[test]
fn a_tie_of_code_is_never_settled_by_choice() {
    // Two new functions of the old one's code under names it lacks.
    let old = [member("a.o", "one", "same", &[1, 2])];
    let new = [
        member("a.o", "two", "same", &[1, 2]),
        member("a.o", "three", "same", &[1, 2]),
    ];
    let entries = compare(&old, &new);
    assert!(!paired(&entries[0].status), "{entries:?}");
}

#[test]
fn the_report_renders_every_status_with_its_candidates() {
    let old = [
        member("a.o", "same", "c0", &[1, 2]),
        member("z.o", "f", "c1", &[3, 4, 5, 6]),
    ];
    let new = [
        member("a.o", "same", "c0", &[1, 2]),
        member("a.o", "f", "c2", &[3, 4, 5, 9]),
        member("b.o", "f", "c3", &[3, 4, 5, 8]),
    ];
    let entries = compare(&old, &new);
    assert_eq!(
        render(&entries, false),
        "z.o\tf\tambiguous\tcandidates a.o::f b.o::f\n\
         a.o\tf\tadded-ambiguous\tcandidates z.o::f\n\
         b.o\tf\tadded-ambiguous\tcandidates z.o::f\n"
    );
    assert!(render(&entries, true).starts_with("a.o\tsame\tunchanged\n"));
}

#[test]
fn an_artifact_the_baseline_lacks_is_its_own_line() {
    assert_eq!(
        against_baseline("liba", b"!<arch>\n", None, false).unwrap(),
        "# liba: absent from the baseline\n"
    );
}

#[test]
fn an_artifact_that_is_no_binary_is_not_compare() {
    assert_eq!(
        against_baseline("notes", b"text", Some(b"text"), false).unwrap(),
        ""
    );
}

#[test]
fn an_artifact_and_its_namesake_are_reported_under_its_id() {
    assert_eq!(
        against_baseline("liba", b"!<arch>\n", Some(b"!<arch>\n"), false).unwrap(),
        "# liba: \n# liba: objects: \n"
    );
}

#[test]
fn a_namesake_that_cannot_be_read_is_refused_naming_the_artifact() {
    let refusal = against_baseline("liba", b"!<arch>\n", Some(b"!<arch>\nbroken"), false)
        .unwrap_err()
        .to_string();
    assert!(refusal.starts_with("liba: the old revision: "), "{refusal}");
}

fn object(member: &str, name: &str, content: &str, size: u32) -> Object {
    Object {
        member: member.into(),
        name: name.into(),
        size: oer_portable_values_address_space::Offset::new(size),
        content: content.into(),
        named: content.into(),
    }
}

/// A table whose entries moved is told, though every function that reads it is the same.
#[test]
fn a_data_object_is_compared_by_its_name_and_then_by_its_contents() {
    let old = [
        object("a.o", "same", "c1", 4),
        object("a.o", "table", "c2", 0x18),
        object("a.o", "old_name", "c3", 8),
        object("a.o", "gone", "c4", 8),
        object("b.o", "same", "c1", 4),
    ];
    let mut pointers = object("b.o", "same", "c1", 4);
    pointers.named = "others".into();
    let new = [
        object("a.o", "same", "c1", 4),
        object("a.o", "table", "c2b", 0x1c),
        object("a.o", "new_name", "c3", 8),
        // Equal to the one that is gone, in another member.
        object("c.o", "gone", "c4", 8),
        pointers,
    ];
    let entries = compare_objects(&old, &new);
    let found: Vec<_> = entries
        .iter()
        .map(|entry| (entry.member.as_str(), entry.name.as_str(), &entry.status))
        .collect();
    assert_eq!(
        found,
        [
            ("a.o", "same", &ObjectStatus::Unchanged),
            (
                "a.o",
                "table",
                &ObjectStatus::Changed {
                    old: 0x18,
                    new: 0x1c
                }
            ),
            (
                "a.o",
                "old_name",
                &ObjectStatus::Renamed {
                    new: "new_name".into()
                }
            ),
            ("a.o", "gone", &ObjectStatus::Removed),
            ("b.o", "same", &ObjectStatus::ReferencesRenamed),
            ("c.o", "gone", &ObjectStatus::Added),
        ]
    );
    assert_eq!(
        summary_of_objects(&entries),
        "added=1 changed=1 references-renamed=1 removed=1 renamed=1 unchanged=1"
    );
    assert!(
        render_objects(&entries, false)
            .contains("a.o\ttable\tobject\tchanged\tsize 0x18 -> 0x1c\n")
    );
}

/// The compiler's numbers move: the table of the old `CSWTCH.7` is the one of its
/// contents, not the one that has its number now.
#[test]
fn a_numbered_object_is_told_by_its_contents_first() {
    let old = [
        object("a.o", "CSWTCH.7", "x", 4),
        object("a.o", "CSWTCH.9", "y", 4),
    ];
    let new = [
        object("a.o", "CSWTCH.7", "n", 4),
        object("a.o", "CSWTCH.8", "x", 4),
        object("a.o", "CSWTCH.10", "y2", 4),
    ];
    let entries = compare_objects(&old, &new);
    let status = |name: &str| {
        &entries
            .iter()
            .find(|entry| entry.name == name)
            .unwrap()
            .status
    };
    assert_eq!(
        status("CSWTCH.7"),
        &ObjectStatus::Renamed {
            new: "CSWTCH.8".into()
        }
    );
    assert_eq!(status("CSWTCH.9"), &ObjectStatus::Removed);
    assert_eq!(status("CSWTCH.10"), &ObjectStatus::Added);
    assert!(!numbered("table") && !numbered("a.b") && numbered("__func__.12"));
}
