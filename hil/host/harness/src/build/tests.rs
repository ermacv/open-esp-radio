//! The build by role, and the cases each build is for.

use std::time::Duration;

use super::*;
use crate::{Failure, Role};

const SERVICE: &[oer_protocols_host_link_wire::Key] = &[];
const ROLES: &[Role] = &[
    Role::new("receiver", "rx-image", &[SERVICE]),
    Role::new("sender", "tx-image", &[SERVICE]),
];
const PAIR: Scenario = Scenario::with_roles("pair", ROLES);
const ONE: Scenario = Scenario::new("one", "image", &[SERVICE]);

fn pass(_: &mut crate::Cx<'_>) -> Result<(), Failure> {
    Ok(())
}

const SIXTEEN: &[Case] = &[
    Case {
        name: "case-c",
        within: Duration::from_secs(60),
        run: pass,
    },
    Case {
        name: "ring-full",
        within: Duration::from_secs(60),
        run: pass,
    },
];
const SIX: &[Case] = &[Case {
    name: "whole-list",
    within: Duration::from_secs(60),
    run: pass,
}];
const GROUPS: [Group; 2] = [
    Group::built(&[("receiver", &[])], SIXTEEN),
    Group::built(&[("receiver", &["small-ring"])], SIX),
];

fn features(given: &[&str]) -> Result<RoleFeatures, String> {
    let given: Vec<String> = given.iter().map(|each| (*each).to_owned()).collect();
    RoleFeatures::parse(&PAIR, &given)
}

fn names(selected: &[&Case]) -> Vec<&'static str> {
    selected.iter().map(|case| case.name).collect()
}

#[test]
fn a_run_without_the_feature_selects_the_plain_group_and_with_it_the_other() {
    let plain = features(&[]).unwrap();
    let chosen = select(&PAIR, &GROUPS, &plain, &[]).unwrap();
    assert_eq!(names(&chosen), ["case-c", "ring-full"]);
    let small = features(&["receiver=small-ring"]).unwrap();
    let chosen = select(&PAIR, &GROUPS, &small, &[]).unwrap();
    assert_eq!(names(&chosen), ["whole-list"]);
}

#[test]
fn a_group_for_any_build_is_in_every_run() {
    let groups = [
        Group::any(SIXTEEN),
        Group::built(&[("receiver", &["small-ring"])], SIX),
    ];
    let small = features(&["receiver=small-ring"]).unwrap();
    let chosen = select(&PAIR, &groups, &small, &[]).unwrap();
    assert_eq!(names(&chosen), ["case-c", "ring-full", "whole-list"]);
}

#[test]
fn a_case_named_for_another_build_is_refused_and_says_its_build() {
    let plain = features(&[]).unwrap();
    let Err(refused) = select(&PAIR, &GROUPS, &plain, &["whole-list".to_owned()]) else {
        panic!("refused");
    };
    assert!(refused.contains("receiver=small-ring"), "{refused}");
    let small = features(&["receiver=small-ring"]).unwrap();
    let Err(refused) = select(&PAIR, &GROUPS, &small, &["ring-full".to_owned()]) else {
        panic!("refused");
    };
    assert!(refused.contains("receiver without features"), "{refused}");
    assert!(select(&PAIR, &GROUPS, &plain, &["nothing".to_owned()]).is_err());
}

/// A case that judges by what another one kept is not run without it; a run of every case has it.
#[test]
fn a_case_named_without_the_one_it_stands_behind_is_refused_and_names_it() {
    let groups = [Group::built(&[("receiver", &[])], SIXTEEN).behind(&[("ring-full", "case-c")])];
    let plain = features(&[]).unwrap();
    let chosen = |names: &[&str]| {
        let names: Vec<_> = names.iter().map(|name| (*name).to_owned()).collect();
        select(&PAIR, &groups, &plain, &names).map(|cases| cases.len())
    };
    let refused = chosen(&["ring-full"]).unwrap_err();
    assert!(refused.contains("--case case-c"), "{refused}");
    assert_eq!(chosen(&["ring-full", "case-c"]), Ok(2));
    assert_eq!(chosen(&["case-c"]), Ok(1));
    assert_eq!(chosen(&[]), Ok(2));
}

#[test]
fn features_by_role_reach_only_their_role_s_build() {
    let built = features(&["receiver=small-ring", "sender=quiet", "receiver=trace"]).unwrap();
    let of = |role| built.of(role).map(|features| features.join(","));
    assert_eq!(of("receiver").as_deref(), Some("small-ring,trace"));
    assert_eq!(of("sender").as_deref(), Some("quiet"));
    // A role that the scenario has not is no role without features.
    assert_eq!(of("listener"), None);
    assert!(!built.meets(Build::Roles(&[("receiver", &["small-ring"])])));
    assert!(built.meets(Build::Roles(&[
        ("receiver", &["trace", "small-ring"]),
        ("sender", &["quiet"])
    ])));
}

#[test]
fn a_bare_feature_is_refused_for_several_devices_and_kept_for_one() {
    let refused = features(&["small-ring"]).unwrap_err();
    assert!(
        refused.contains("--features small-ring names no role"),
        "{refused}"
    );
    assert!(refused.contains("receiver, sender"), "{refused}");
    let one = RoleFeatures::parse(&ONE, &["small-ring".to_owned()]).unwrap();
    assert_eq!(one.of("dut"), Some(&["small-ring".to_owned()][..]));
}

#[test]
fn a_feature_for_a_role_the_scenario_lacks_is_refused() {
    let refused = features(&["relay=small-ring"]).unwrap_err();
    assert!(refused.contains("no role `relay`"), "{refused}");
    let refused = RoleFeatures::parse(&ONE, &["receiver=x".to_owned()]).unwrap_err();
    assert!(refused.contains("no role `receiver`"), "{refused}");
}

#[test]
fn a_run_whose_build_no_group_is_for_is_refused_with_the_groups_builds() {
    let other = features(&["receiver=trace"]).unwrap();
    let Err(refused) = select(&PAIR, &GROUPS, &other, &[]) else {
        panic!("refused");
    };
    assert!(refused.contains("receiver without features"), "{refused}");
    assert!(refused.contains("receiver=small-ring"), "{refused}");
}

#[test]
fn a_case_name_in_two_groups_is_refused_naming_both() {
    const AGAIN: &[Case] = &[Case {
        name: "case-c",
        within: Duration::from_secs(60),
        run: pass,
    }];
    let groups = [
        Group::built(&[("receiver", &[])], SIXTEEN),
        Group::built(&[("receiver", &["small-ring"])], AGAIN),
    ];
    let plain = features(&[]).unwrap();
    let Err(refused) = select(&PAIR, &groups, &plain, &[]) else {
        panic!("refused");
    };
    assert!(refused.contains("`case-c` is in two groups"), "{refused}");
    assert!(refused.contains("receiver without features"), "{refused}");
    assert!(refused.contains("receiver=small-ring"), "{refused}");
}

/// The router is taken for the cases that listen, and for no other run of the scenario.
#[test]
fn a_run_needs_what_the_groups_of_its_cases_need() {
    const AIR: &[Case] = &[Case {
        name: "heard",
        within: Duration::from_secs(60),
        run: pass,
    }];
    const ROUTER: Need = Need::Exclusive("router");
    let groups = [
        Group::built(&[("receiver", &[])], SIXTEEN),
        Group::built(&[("receiver", &[])], AIR).leasing(&[ROUTER]),
    ];
    let plain = features(&[]).unwrap();
    let need = |names: &[&str]| {
        let names = names
            .iter()
            .map(|name| (*name).to_owned())
            .collect::<Vec<_>>();
        needs(&groups, &select(&PAIR, &groups, &plain, &names).unwrap())
    };
    assert_eq!(need(&["case-c"]), []);
    assert_eq!(need(&["heard"]), [ROUTER]);
    assert_eq!(need(&[]), [ROUTER]);
}

/// Each build once, with the cases that are for it; those for any build on the images as they are.
#[test]
fn a_walk_has_a_run_for_each_build_and_each_case_once() {
    const MORE: &[Case] = &[Case {
        name: "more",
        within: Duration::from_secs(60),
        run: pass,
    }];
    let groups = [
        Group::built(
            &[("receiver", &["small-ring"]), ("sender", &["quiet"])],
            SIX,
        ),
        Group::any(SIXTEEN),
        Group::built(&[("receiver", &[])], MORE),
    ];
    let walked = |names: &[&str]| {
        let names = names
            .iter()
            .map(|name| (*name).to_owned())
            .collect::<Vec<_>>();
        walk(&groups, &names)
    };
    let steps = walked(&[]).unwrap();
    let told = steps
        .iter()
        .map(|step| (step.features.join(" "), step.cases.join(" ")))
        .collect::<Vec<_>>();
    assert_eq!(
        told,
        [
            (
                "receiver=small-ring sender=quiet".to_owned(),
                "whole-list".to_owned()
            ),
            (String::new(), "case-c ring-full more".to_owned()),
        ]
    );
    // Each step is a run that its own features meet.
    for step in &steps {
        let built = RoleFeatures::parse(&PAIR, &step.features).unwrap();
        assert_eq!(
            select(&PAIR, &groups, &built, &step.cases).unwrap().len(),
            step.cases.len()
        );
    }
    assert_eq!(steps[1].at_the_most(&groups), Duration::from_secs(180));
    // A case that is named walks its own build alone.
    let one = walked(&["ring-full"]).unwrap();
    assert_eq!(one.len(), 1);
    assert_eq!(
        (one[0].features.len(), one[0].cases.join(" ")),
        (0, "ring-full".to_owned())
    );
    assert!(walked(&["nothing"]).is_err());
}
