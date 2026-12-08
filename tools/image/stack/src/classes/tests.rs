use super::*;
use crate::archive::{Entry, Prebuilt, Read as ArchiveRead, Site};
use crate::taken::{
    BodilessKind, Call, Coverage, Edge, Forging, Form, Generation, Read, Refusal, Retyping, Target,
    Unit,
};

const WAKE: u32 = 0x100;
const DROP: u32 = 0x200;
const POLL: u32 = 0x300;
const OTHER: u32 = 0x400;
const OUTLINED: u32 = 0x500;
const SITE: u32 = POLL + 0x10;

fn pointer(signature: &str) -> Class {
    Class::Pointer {
        signature: signature.into(),
    }
}

fn waker() -> Class {
    pointer("unsafe fn(*const ())")
}

fn target(symbol: &str, class: Class) -> Target {
    Target {
        symbol: symbol.into(),
        form: Form::Static,
        class,
        by: "VTABLE".into(),
    }
}

fn instance(symbol: &str) -> Read {
    Read {
        symbol: symbol.into(),
        generated: Generation::Generated,
    }
}

fn edge(caller: &str, callee: &str) -> Edge {
    Edge {
        caller: caller.into(),
        callee: callee.into(),
    }
}

/// `poll` calls `inner`, which calls through a waker pointer; `wake` and
/// `drop_waker` are the members of that class, `other` of another.
fn fact() -> taken::Fact {
    taken::Fact {
        instances: Vec::from([instance("poll"), instance("inner")]),
        edges: Vec::from([edge("poll", "inner")]),
        calls: Vec::from([Call {
            instance: "inner".into(),
            class: waker(),
        }]),
        targets: Vec::from([
            target("wake", waker()),
            target("drop_waker", waker()),
            target("other", pointer("fn(u32)")),
        ]),
        ..taken::Fact::default()
    }
}

fn view() -> (View, BTreeMap<u32, u32>) {
    let functions = BTreeMap::from([
        (WAKE, Vec::from(["wake".to_owned()])),
        (DROP, Vec::from(["drop_waker".to_owned()])),
        (POLL, Vec::from(["poll".to_owned()])),
        (OTHER, Vec::from(["other".to_owned()])),
    ]);
    let sizes = functions.keys().map(|&entry| (entry, 0x40)).collect();
    (
        View {
            functions,
            sites: Vec::from([(SITE, POLL)]),
            // The vtable in data holds both waker functions.
            addresses: Vec::from([(0x9000, WAKE), (0x9004, DROP)]),
            declared: BTreeSet::new(),
            declared_holders: Vec::new(),
        },
        sizes,
    )
}

fn of(view: &(View, BTreeMap<u32, u32>), fact: &taken::Fact) -> Resolutions {
    resolutions(&view.0, &view.1, fact)
}

fn reasons(resolutions: &Resolutions) -> Vec<Reason> {
    resolutions
        .refusals()
        .map(|refused| refused.reason)
        .collect()
}

#[test]
fn a_site_reaches_the_members_of_its_closures_classes() {
    let resolutions = of(&view(), &fact());
    let resolution = resolutions.get(SITE).expect("the site is resolved");
    assert_eq!(resolution.targets, BTreeSet::from([WAKE, DROP]));
    assert_eq!(resolution.facts, BTreeSet::from([Fact::Classes]));
    assert!(reasons(&resolutions).is_empty());
}

#[test]
fn a_retyping_gives_a_class_the_members_of_the_class_retyped_into_it() {
    let mut fact = fact();
    fact.retypings.push(Retyping {
        instance: "poll".into(),
        from: pointer("fn(u32)"),
        to: waker(),
    });
    let resolutions = of(&view(), &fact);
    assert_eq!(
        resolutions.get(SITE).expect("resolved").targets,
        BTreeSet::from([WAKE, DROP, OTHER])
    );
}

#[test]
fn a_site_whose_classes_have_no_member_is_refused_with_its_function_and_classes() {
    let mut fact = fact();
    fact.targets.retain(|target| target.class != waker());
    let resolutions = of(&view(), &fact);
    assert!(resolutions.get(SITE).is_none());
    let refused = resolutions.refused_site(SITE).expect("refused");
    assert_eq!(refused.reason, Reason::NoClassMember);
    assert!(refused.detail.contains("poll+0x10"), "{}", refused.detail);
    assert!(
        refused.detail.contains("unsafe fn(*const ())"),
        "{}",
        refused.detail
    );
    // A site whose closure makes no indirect call at all names no class.
    let mut fact = self::fact();
    fact.calls.clear();
    let resolutions = of(&view(), &fact);
    assert!(
        resolutions
            .refused_site(SITE)
            .is_some_and(|refused| refused.detail.contains("no class"))
    );
}

#[test]
fn the_refusal_holds_whatever_another_fact_gives_the_site() {
    let mut fact = fact();
    fact.targets.clear();
    let mut resolutions = Resolutions::new();
    // Today's fact gives the site a target.
    resolutions.add(SITE, Fact::WakerVtables, [WAKE]);
    resolutions.extend(of(&view(), &fact));
    assert!(resolutions.get(SITE).is_some_and(|r| r.resolves()));
    assert!(resolutions.refused_site(SITE).is_some());
}

/// The fact with `poll` calling the archive's `outlined`, read as `read`.
fn with_archive(read: ArchiveRead) -> taken::Fact {
    let mut fact = fact();
    fact.edges.push(edge("poll", "outlined"));
    fact.bodiless.push(taken::Bodiless {
        symbol: "outlined".into(),
        kind: BodilessKind::Item,
    });
    fact.prebuilt = Prebuilt {
        read: Vec::from([read]),
        missing: Vec::new(),
    };
    fact
}

fn outlined(exits: Vec<Exit>, entries: Vec<Entry>, writes_t0: bool) -> ArchiveRead {
    ArchiveRead {
        symbol: "outlined".into(),
        archive: "core".into(),
        member: "core.o".into(),
        instructions: 2,
        indirect: Vec::new(),
        exits,
        writes_t0,
        entries,
        transfers: Vec::new(),
        addresses: Vec::new(),
        undecoded: Vec::new(),
    }
}

fn t0_return() -> Exit {
    Exit::Return {
        offset: 4,
        register: Reg::T0.number(),
    }
}

fn linking(register: Reg) -> Entry {
    Entry {
        caller: "caller".into(),
        link: register.number(),
    }
}

#[test]
fn an_archive_function_with_an_indirect_site_refuses_the_function_whose_closure_reaches_it() {
    let mut read = outlined(
        Vec::from([Exit::Return {
            offset: 4,
            register: Reg::RA.number(),
        }]),
        Vec::new(),
        false,
    );
    read.indirect.push(Site {
        offset: 0,
        text: "jalr a5".into(),
        base: 15,
        link: 1,
    });
    let resolutions = of(&view(), &with_archive(read));
    let refused = resolutions.refused_function(POLL);
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].reason, Reason::PrebuiltSite);
    assert!(
        refused[0].detail.contains("outlined"),
        "{}",
        refused[0].detail
    );
    // An unread offset refuses the same way.
    let mut read = outlined(Vec::new(), Vec::new(), false);
    read.undecoded.push(2);
    assert_eq!(
        of(&view(), &with_archive(read))
            .refused_function(POLL)
            .len(),
        1
    );
}

#[test]
fn a_return_through_t0_is_a_return_only_where_rule_3_holds() {
    // Every entry links t0, t0 is not written, one exit: a return.
    let read = outlined(
        Vec::from([t0_return()]),
        Vec::from([linking(Reg::T0)]),
        false,
    );
    assert!(
        of(&view(), &with_archive(read))
            .refused_function(POLL)
            .is_empty()
    );
    // An entry linking ra.
    let read = outlined(
        Vec::from([t0_return()]),
        Vec::from([linking(Reg::T0), linking(Reg::RA)]),
        false,
    );
    assert_eq!(
        of(&view(), &with_archive(read))
            .refused_function(POLL)
            .len(),
        1
    );
    // t0 written.
    let read = outlined(
        Vec::from([t0_return()]),
        Vec::from([linking(Reg::T0)]),
        true,
    );
    assert_eq!(
        of(&view(), &with_archive(read))
            .refused_function(POLL)
            .len(),
        1
    );
    // A second way out.
    let read = outlined(
        Vec::from([
            t0_return(),
            Exit::Return {
                offset: 8,
                register: Reg::RA.number(),
            },
        ]),
        Vec::from([linking(Reg::T0)]),
        false,
    );
    assert_eq!(
        of(&view(), &with_archive(read))
            .refused_function(POLL)
            .len(),
        1
    );
}

#[test]
fn an_archive_function_the_image_holds_is_refused_where_reached() {
    let mut read = outlined(Vec::new(), Vec::new(), false);
    read.indirect.push(Site {
        offset: 0,
        text: "jr a5".into(),
        base: 15,
        link: 0,
    });
    let mut fact = fact();
    fact.prebuilt.read.push(read);
    let mut view = view();
    view.0
        .functions
        .insert(OUTLINED, Vec::from(["outlined".to_owned()]));
    view.1.insert(OUTLINED, 0x40);
    let resolutions = of(&view, &fact);
    assert_eq!(resolutions.refused_function(OUTLINED).len(), 1);
    assert!(resolutions.refused_function(POLL).is_empty());
}

#[test]
fn the_census_refuses_an_address_no_class_root_or_archive_explains() {
    let mut view = view();
    // `other`'s address is held in `poll`'s code: a member of a class.
    view.0.addresses.push((POLL + 4, OTHER));
    assert!(reasons(&of(&view, &fact())).is_empty());
    // `poll`'s address held in data: no member, no root.
    view.0.addresses.push((0x9008, POLL));
    let resolutions = of(&view, &fact());
    let refused: Vec<&Refused> = resolutions.refused_image().iter().collect();
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].reason, Reason::Unexplained);
    assert_eq!(refused[0].at, 0x9008);
    assert!(refused[0].detail.contains("poll"), "{}", refused[0].detail);
    // Declared, it is explained.
    view.0.declared.insert(POLL);
    assert!(reasons(&of(&view, &fact())).is_empty());
    // Held in a generated table whose every word the hardware enters, it
    // is declared by its generator.
    view.0.declared.clear();
    view.0.declared_holders.push((0x9008, 0x900c));
    assert!(reasons(&of(&view, &fact())).is_empty());
    view.0.declared_holders.clear();
    // Made by an archive function, it is the prebuilt part's.
    view.0.declared.clear();
    view.0.addresses.pop();
    view.0.addresses.push((OUTLINED + 4, POLL));
    view.0
        .functions
        .insert(OUTLINED, Vec::from(["outlined".to_owned()]));
    view.1.insert(OUTLINED, 0x40);
    let fact = with_archive(outlined(Vec::new(), Vec::new(), false));
    assert!(reasons(&of(&view, &fact)).is_empty());
}

#[test]
fn missing_facts_and_a_forging_form_refuse_the_image() {
    let mut fact = fact();
    fact.units.push(Unit {
        name: "library".into(),
        file: "/deps/library-1.taken.json".into(),
        coverage: Coverage::Missing {
            why: "names another hash".into(),
        },
    });
    fact.refusals.push(Refusal {
        instance: "poll".into(),
        form: Forging::Transmute,
        detail: "usize into fn()".into(),
        span: "src/lib.rs:1".into(),
    });
    let resolutions = of(&view(), &fact);
    let reasons: Vec<Reason> = resolutions
        .refused_image()
        .iter()
        .map(|refused| refused.reason)
        .collect();
    assert_eq!(reasons, [Reason::FactsMissing, Reason::Forged]);
    assert!(resolutions.refused_image()[0].detail.contains("library"));
}
