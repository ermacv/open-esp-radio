use super::*;
use crate::archive::{Entry, Prebuilt, Read as ArchiveRead, Site};
use crate::taken::{
    BodilessKind, Call, Coverage, Edge, Forging, Form, Generation, Read, Refusal, Retyping, Target,
    Unit,
};
use crate::tests::at;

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

fn view() -> (View, BTreeMap<Address<Image>, Offset>) {
    let functions = BTreeMap::from([
        (at(WAKE), Vec::from(["wake".to_owned()])),
        (at(DROP), Vec::from(["drop_waker".to_owned()])),
        (at(POLL), Vec::from(["poll".to_owned()])),
        (at(OTHER), Vec::from(["other".to_owned()])),
    ]);
    let sizes = functions
        .keys()
        .map(|&entry| (entry, Offset::new(0x40)))
        .collect();
    (
        View {
            functions,
            sites: Vec::from([(at(SITE), at(POLL))]),
            // The vtable in data holds both waker functions, and another word
            // the function of the other class.
            addresses: Vec::from([
                (at(0x9000), at(WAKE)),
                (at(0x9004), at(DROP)),
                (at(0x9008), at(OTHER)),
            ]),
            declared: BTreeSet::new(),
            declared_holders: Vec::new(),
            inside: Vec::new(),
            ..View::default()
        },
        sizes,
    )
}

/// The image's waker vtable's functions: `wake` and `drop_waker`.
fn vtable() -> BTreeSet<Address<Image>> {
    BTreeSet::from([WAKE, DROP].map(at))
}

fn of(view: &(View, BTreeMap<Address<Image>, Offset>), fact: &taken::Fact) -> Resolutions {
    resolutions(&view.0, &view.1, fact, &vtable())
}

/// [`of`] with every function of the view admitted: what the closure gives
/// a site, the rule's refusal aside.
fn closure_of(view: &(View, BTreeMap<Address<Image>, Offset>), fact: &taken::Fact) -> Resolutions {
    let every = view.0.functions.keys().copied().collect();
    resolutions(&view.0, &view.1, fact, &every)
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
    let resolution = resolutions.get(at(SITE)).expect("the site is resolved");
    assert_eq!(resolution.targets, BTreeSet::from([WAKE, DROP].map(at)));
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
    // `other` joins the waker's class: the site now reaches a function
    // outside the vtable, which the rule refuses.
    let resolutions = of(&view(), &fact);
    assert!(resolutions.get(at(SITE)).is_none());
    let refused = resolutions.refused_site(at(SITE)).expect("refused");
    assert_eq!(refused.reason, Reason::ClassBeyondWaker);
    assert!(refused.detail.contains("other"), "{}", refused.detail);
}

#[test]
fn a_wake_through_the_vtable_is_admitted() {
    // The site's classes reach `wake` and `drop_waker`, the vtable's.
    let resolutions = of(&view(), &fact());
    assert!(
        resolutions
            .get(at(SITE))
            .is_some_and(|resolution| resolution.resolves())
    );
    assert!(resolutions.refused_site(at(SITE)).is_none());
}

#[test]
fn a_call_through_a_function_pointer_is_refused_with_its_site_function_and_class() {
    // `inner` calls through a `fn(u32)` too, whose member is `other`.
    let mut fact = fact();
    fact.calls.push(Call {
        instance: "inner".into(),
        class: pointer("fn(u32)"),
    });
    let resolutions = of(&view(), &fact);
    assert!(resolutions.get(at(SITE)).is_none());
    let refused = resolutions.refused_site(at(SITE)).expect("refused");
    assert_eq!(refused.reason, Reason::ClassBeyondWaker);
    for named in ["poll+0x10", "fn(u32)", "other"] {
        assert!(
            refused.detail.contains(named),
            "{named}: {}",
            refused.detail
        );
    }
    // The waker's class, which gives only the vtable's functions, is not
    // named as the one beyond it.
    assert!(!refused.detail.contains("*const ()"), "{}", refused.detail);
    // An image without a waker vtable admits no site the classes resolve.
    let view = view();
    let without = super::resolutions(&view.0, &view.1, &self::fact(), &BTreeSet::new());
    assert_eq!(
        without.refused_site(at(SITE)).map(|refused| refused.reason),
        Some(Reason::ClassBeyondWaker)
    );
}

#[test]
fn a_site_whose_classes_have_no_member_is_refused_with_its_function_and_classes() {
    let mut fact = fact();
    fact.targets.retain(|target| target.class != waker());
    let resolutions = of(&view(), &fact);
    assert!(resolutions.get(at(SITE)).is_none());
    let refused = resolutions.refused_site(at(SITE)).expect("refused");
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
            .refused_site(at(SITE))
            .is_some_and(|refused| refused.detail.contains("no class"))
    );
}

#[test]
fn the_refusal_holds_whatever_another_fact_gives_the_site() {
    let mut fact = fact();
    fact.targets.clear();
    let mut resolutions = Resolutions::new();
    // Today's fact gives the site a target.
    resolutions.add(at(SITE), Fact::Classes, [WAKE].map(at));
    resolutions.extend(of(&view(), &fact));
    assert!(resolutions.get(at(SITE)).is_some_and(|r| r.resolves()));
    assert!(resolutions.refused_site(at(SITE)).is_some());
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
        methods: Vec::new(),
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
    let refused = resolutions.refused_function(at(POLL));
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
            .refused_function(at(POLL))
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
            .refused_function(at(POLL))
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
            .refused_function(at(POLL))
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
            .refused_function(at(POLL))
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
            .refused_function(at(POLL))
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
        .insert(at(OUTLINED), Vec::from(["outlined".to_owned()]));
    view.1.insert(at(OUTLINED), Offset::new(0x40));
    let resolutions = of(&view, &fact);
    assert_eq!(resolutions.refused_function(at(OUTLINED)).len(), 1);
    assert!(resolutions.refused_function(at(POLL)).is_empty());
}

#[test]
fn the_census_refuses_an_address_no_class_root_or_archive_explains() {
    let mut view = view();
    // `other`'s address is held in `poll`'s code: a member of a class.
    view.0.addresses.push((at(POLL + 4), at(OTHER)));
    assert!(reasons(&of(&view, &fact())).is_empty());
    // `poll`'s address held in data: no member, no root.
    view.0.addresses.push((at(0x9008), at(POLL)));
    let resolutions = of(&view, &fact());
    let refused: Vec<&crate::Refused> = resolutions.refused_bounds().iter().collect();
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].reason, Reason::Unexplained);
    assert_eq!(refused[0].at, crate::Place::Held(at(0x9008)));
    assert!(refused[0].detail.contains("poll"), "{}", refused[0].detail);
    // Declared, it is explained.
    view.0.declared.insert(at(POLL));
    assert!(reasons(&of(&view, &fact())).is_empty());
    // Held in a generated table whose every word the hardware enters, it
    // is declared by its generator.
    view.0.declared.clear();
    view.0.declared_holders.push((at(0x9008), at(0x900c)));
    assert!(reasons(&of(&view, &fact())).is_empty());
    view.0.declared_holders.clear();
    // Made by an archive function, it is the prebuilt part's.
    view.0.declared.clear();
    view.0.addresses.pop();
    view.0.addresses.push((at(OUTLINED + 4), at(POLL)));
    view.0
        .functions
        .insert(at(OUTLINED), Vec::from(["outlined".to_owned()]));
    view.1.insert(at(OUTLINED), Offset::new(0x40));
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
        .refused_facts()
        .iter()
        .map(|refused| refused.reason)
        .collect();
    assert_eq!(reasons, [Reason::FactsMissing, Reason::Forged]);
    assert!(resolutions.refused_facts()[0].detail.contains("library"));
    // The facts' refusals are no refusal of every bound.
    assert!(resolutions.refused_bounds().is_empty());
}

/// What the driver could not read is missing from the facts, and says so.
#[test]
fn an_error_of_the_driver_refuses_the_facts() {
    let mut fact = fact();
    fact.errors.push("library: poll: a call's type".into());
    let resolutions = of(&view(), &fact);
    let refused = resolutions.refused_facts();
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].reason, Reason::FactsMissing);
    assert!(refused[0].detail.contains("a call's type"));
}

/// A callee nobody read may call anything. A constructor calls nothing, and the
/// code of a function the image names is read there.
#[test]
fn a_callee_without_a_body_refuses_the_facts() {
    let bodiless = |symbol: &str, kind| taken::Bodiless {
        symbol: symbol.into(),
        kind,
    };
    let mut fact = fact();
    fact.bodiless = Vec::from([
        bodiless("Variant", BodilessKind::Constructor),
        bodiless("other", BodilessKind::Foreign),
    ]);
    assert!(of(&view(), &fact).refused_facts().is_empty());
    for kind in [
        BodilessKind::Item,
        BodilessKind::Foreign,
        BodilessKind::Shim,
    ] {
        fact.bodiless.push(bodiless("unread", kind));
        let resolutions = of(&view(), &fact);
        let refused = resolutions.refused_facts();
        assert_eq!(refused.len(), 1, "{kind:?}");
        assert_eq!(refused[0].reason, Reason::FactsMissing);
        assert!(refused[0].detail.contains("unread"));
        fact.bodiless.pop();
    }
}

/// One body under two names is two instances: the calls of both are its own.
#[test]
fn a_body_of_several_names_has_the_classes_of_each() {
    let mut view = view();
    let names = view.0.functions.get_mut(&at(POLL)).expect("`poll`");
    names.insert(0, "twin".into());
    let mut fact = fact();
    // The first name's instance calls nothing.
    fact.instances.push(instance("twin"));
    let resolutions = of(&view, &fact);
    assert!(
        reasons(&resolutions).is_empty(),
        "{:?}",
        reasons(&resolutions)
    );
}

#[test]
fn a_return_through_t0_into_a_function_nothing_is_seen_to_enter_is_refused() {
    let read = outlined(Vec::from([t0_return()]), Vec::new(), false);
    assert_eq!(
        of(&view(), &with_archive(read))
            .refused_function(at(POLL))
            .len(),
        1
    );
}

#[test]
fn the_closure_crosses_a_first_archive_function_both_ways() {
    // `poll` calls the archive's clean `outlined`, which leads to the
    // archive's `deeper` with an indirect site: `poll` is refused.
    let mut first = outlined(Vec::new(), Vec::new(), false);
    first.transfers.push("deeper".into());
    let mut deeper = outlined(Vec::new(), Vec::new(), false);
    deeper.symbol = "deeper".into();
    deeper.indirect.push(Site {
        offset: 0,
        text: "jalr a5".into(),
        base: 15,
        link: 1,
    });
    let mut fact = with_archive(first.clone());
    fact.prebuilt.read.push(deeper);
    let refused = of(&view(), &fact);
    assert_eq!(refused.refused_function(at(POLL)).len(), 1);
    assert!(
        refused.refused_function(at(POLL))[0]
            .detail
            .contains("deeper")
    );
    // `outlined` leads back into ours, to `back`, which calls another
    // class: `poll`'s site reaches its members.
    first.transfers = Vec::from(["back".to_owned()]);
    let mut fact = with_archive(first);
    fact.calls.clear();
    fact.instances.push(instance("back"));
    fact.calls.push(Call {
        instance: "back".into(),
        class: pointer("fn(u32)"),
    });
    let resolutions = closure_of(&view(), &fact);
    assert_eq!(
        resolutions.get(at(SITE)).expect("resolved").targets,
        BTreeSet::from([OTHER].map(at))
    );
}

#[test]
fn the_closure_crosses_an_indirect_call_into_its_classes_members() {
    // `poll`'s one indirect call is of the waker's class; `wake`, its
    // member with a body of ours, calls `fn(u32)`: the site reaches both
    // classes' members.
    let mut fact = fact();
    fact.edges.clear();
    fact.calls = Vec::from([
        Call {
            instance: "poll".into(),
            class: waker(),
        },
        Call {
            instance: "wake".into(),
            class: pointer("fn(u32)"),
        },
    ]);
    fact.instances.push(instance("wake"));
    let resolutions = closure_of(&view(), &fact);
    assert_eq!(
        resolutions.get(at(SITE)).expect("resolved").targets,
        BTreeSet::from([WAKE, DROP, OTHER].map(at))
    );
}

#[test]
fn an_address_just_past_a_declared_holder_is_not_its() {
    let mut view = view();
    view.0.addresses.push((at(0x900c), at(POLL)));
    view.0.declared_holders.push((at(0x9008), at(0x900c)));
    let resolutions = of(&view, &fact());
    assert_eq!(resolutions.refused_bounds().len(), 1);
    assert_eq!(
        resolutions.refused_bounds()[0].at,
        crate::Place::Held(at(0x900c))
    );
}

#[test]
fn an_unexplained_address_held_in_a_function_of_ours_is_refused() {
    let mut view = view();
    // `poll`'s code makes `poll`'s own address: no member, no root, and
    // `poll` is no archive function.
    view.0.addresses.push((at(POLL + 8), at(POLL)));
    let resolutions = of(&view, &fact());
    let refused = resolutions.refused_bounds();
    assert_eq!(refused.len(), 1);
    assert!(
        refused[0].detail.contains("in poll"),
        "{}",
        refused[0].detail
    );
}

/// A linked RV32 executable on bytes: `.text` at `BASE` with `f` (a
/// function of seven words) and `g` (one `ret`); a local label
/// `.Lpcrel_hi0` at `f`'s entry, where its `auipc` lies; a linker script's
/// absolute symbol `__bound` equal to `f`'s entry; and in `.rela.text`:
/// - `PCREL_HI20` at `f` naming `g` (a use that makes `g`'s address),
/// - `PCREL_LO12_I` at `f + 4` naming `.Lpcrel_hi0` (its low part),
/// - `RELAX` at `f` naming `f` (a hint),
/// - `PCREL_HI20` at `f + 8` naming `__bound` (a section's bound),
/// - `HI20` at `f + 12` naming `g` (a use that makes `g`'s address),
/// - `LO12_I` at `f + 16` naming `g` (its low part),
/// - `PCREL_HI20` at `f + 20` naming the section, two bytes past `g`'s entry.
fn relocated() -> Vec<u8> {
    use oer_analysis_riscv_program::rv32::{
        R_RISCV_HI20, R_RISCV_LO12_I, R_RISCV_PCREL_HI20, R_RISCV_PCREL_LO12_I, R_RISCV_RELAX,
    };
    const BASE: u32 = 0x1000;
    let f = BASE;
    let g = BASE + 28;
    let auipc = |rd: u32, from: u32, to: u32| {
        let offset = to.wrapping_sub(from);
        (offset.wrapping_add(0x800) & 0xffff_f000) | rd << 7 | 0x17
    };
    let addi = |rd: u32, from: u32, to: u32| {
        let offset = to.wrapping_sub(from);
        let low = offset.wrapping_sub(offset.wrapping_add(0x800) & 0xffff_f000);
        (low & 0xfff) << 20 | rd << 15 | rd << 7 | 0x13
    };
    const RET: u32 = 0x0000_8067;
    let lui = |rd: u32, to: u32| (to.wrapping_add(0x800) & 0xffff_f000) | rd << 7 | 0x37;
    let words = [
        auipc(10, f, g),
        addi(10, f, g),
        auipc(11, f + 8, f),
        lui(12, g),
        addi(12, 0, g),
        auipc(13, f + 20, g + 2),
        RET,
        RET,
    ];
    let text: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    // Symbols: null, `.Lpcrel_hi0` (local), then the globals.
    let names = b"\0.Lpcrel_hi0\0f\0g\0__bound\0";
    let symbol = |name: u32, value: u32, size: u32, info: u8, section: u16| {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&name.to_le_bytes());
        bytes.extend_from_slice(&value.to_le_bytes());
        bytes.extend_from_slice(&size.to_le_bytes());
        bytes.push(info);
        bytes.push(0);
        bytes.extend_from_slice(&section.to_le_bytes());
        bytes
    };
    let mut symtab = vec![0u8; 16];
    symtab.extend(symbol(1, f, 0, 0x00, 1)); // 1: local NOTYPE in .text
    symtab.extend(symbol(0, BASE, 0, 0x03, 1)); // 2: local SECTION of .text
    symtab.extend(symbol(13, f, 28, 0x12, 1)); // 3: global FUNC
    symtab.extend(symbol(15, g, 4, 0x12, 1)); // 4: global FUNC
    symtab.extend(symbol(17, f, 0, 0x10, 0xfff1)); // 5: global NOTYPE ABS
    let mut rela = Vec::new();
    for (at, kind, index, addend) in [
        (f, R_RISCV_PCREL_HI20, 4u32, 0),
        (f + 4, R_RISCV_PCREL_LO12_I, 1, 0),
        (f, R_RISCV_RELAX, 3, 0),
        (f + 8, R_RISCV_PCREL_HI20, 5, 0),
        (f + 12, R_RISCV_HI20, 4, 0),
        (f + 16, R_RISCV_LO12_I, 4, 0),
        // The section and an offset: an address inside `g`.
        (f + 20, R_RISCV_PCREL_HI20, 2, g + 2 - BASE),
    ] {
        rela.extend_from_slice(&at.to_le_bytes());
        rela.extend_from_slice(&(index << 8 | kind.0).to_le_bytes());
        rela.extend_from_slice(&addend.to_le_bytes());
    }
    let shstrtab = b"\0.text\0.symtab\0.strtab\0.shstrtab\0.rela.text\0.riscv.attributes\0";
    let attributes = crate::tests::attributes(crate::tests::DECLARED);
    let mut out = vec![0u8; 52 + 32];
    let mut place = |bytes: &[u8]| {
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
        let offset = out.len() as u32;
        out.extend_from_slice(bytes);
        offset
    };
    let text_at = place(&text);
    let symtab_at = place(&symtab);
    let strtab_at = place(names);
    let shstrtab_at = place(shstrtab);
    let rela_at = place(&rela);
    let attributes_at = place(&attributes);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
    let sections = out.len() as u32;
    let headers: [[u32; 10]; 7] = [
        [0; 10],
        [1, 1, 6, BASE, text_at, text.len() as u32, 0, 0, 4, 0],
        [7, 2, 0, 0, symtab_at, symtab.len() as u32, 3, 3, 4, 16],
        [15, 3, 0, 0, strtab_at, names.len() as u32, 0, 0, 1, 0],
        [23, 3, 0, 0, shstrtab_at, shstrtab.len() as u32, 0, 0, 1, 0],
        // SHT_RELA with SHF_INFO_LINK for .text (1), symbols in .symtab (2).
        [33, 4, 0x40, 0, rela_at, rela.len() as u32, 2, 1, 4, 12],
        // SHT_RISCV_ATTRIBUTES: the set the image declares.
        [
            44,
            0x7000_0003,
            0,
            0,
            attributes_at,
            attributes.len() as u32,
            0,
            0,
            1,
            0,
        ],
    ];
    for fields in headers {
        for field in fields {
            out.extend_from_slice(&field.to_le_bytes());
        }
    }
    // ELF header: ELFCLASS32, little endian, ET_EXEC, EM_RISCV; one PT_LOAD.
    let mut elf = Vec::new();
    elf.extend_from_slice(b"\x7fELF\x01\x01\x01\0\0\0\0\0\0\0\0\0");
    elf.extend_from_slice(&2u16.to_le_bytes());
    elf.extend_from_slice(&243u16.to_le_bytes());
    for word in [1u32, BASE, 52, sections, 0] {
        elf.extend_from_slice(&word.to_le_bytes());
    }
    for half in [52u16, 32, 1, 40, 7, 4] {
        elf.extend_from_slice(&half.to_le_bytes());
    }
    let length = text.len() as u32;
    for word in [1u32, text_at, BASE, BASE, length, length, 5, 4] {
        elf.extend_from_slice(&word.to_le_bytes());
    }
    elf.extend_from_slice(&out[elf.len()..]);
    elf
}

#[test]
fn the_view_counts_only_the_uses_that_make_a_functions_address() {
    let elf = relocated();
    let analysis = crate::tests::analyze(&elf, &[]).expect("the fixture is analysed");
    let (view, _) = crate::tests::with_facts(&elf, |facts| {
        Ok(super::view(
            facts,
            &analysis,
            BTreeSet::new(),
            Vec::new(),
            &crate::jump_tables::View::default(),
        ))
    })
    .expect("the fixture's facts");
    // `g`'s address made at `f` and at `f + 12` counts, and `f`'s made by the
    // linker script's absolute symbol; the low part naming its `auipc`'s label,
    // equal to `f`'s entry, does not, nor the absolute low part naming `g`; the
    // hint is not in the index of uses at all.
    assert_eq!(
        view.addresses,
        [
            (at(0x1000), at(0x101c)),
            (at(0x1008), at(0x1000)),
            (at(0x100c), at(0x101c))
        ]
    );
    // An address inside `g`, which `f` makes of its section's symbol.
    assert_eq!(view.inside, [(at(0x1014), at(0x101e), at(0x101c))]);
    assert!(view.unread.is_empty());
}

/// A word of a table is no address of another function's inside; the same
/// use without the table is.
#[test]
fn an_address_inside_a_function_is_its_own_or_a_tables() {
    let elf = relocated();
    let analysis = crate::tests::analyze(&elf, &[]).expect("the fixture is analysed");
    let table = crate::jump_tables::Table {
        start: at(0x1014),
        words: Some(Vec::from([0])),
    };
    let (view, _) = crate::tests::with_facts(&elf, |facts| {
        Ok(super::view(
            facts,
            &analysis,
            BTreeSet::new(),
            Vec::new(),
            &crate::jump_tables::View {
                tables: Vec::from([table]),
                made: Vec::new(),
            },
        ))
    })
    .expect("the fixture's facts");
    assert!(view.inside.is_empty());
}

#[test]
fn an_address_inside_a_function_and_one_nobody_can_read_refuse_the_image() {
    let mut view = view();
    view.0.inside.push((at(OUTLINED), at(OTHER + 2), at(OTHER)));
    let resolutions = of(&view, &fact());
    assert_eq!(resolutions.refused_bounds().len(), 1);
    let refused = &resolutions.refused_bounds()[0];
    assert_eq!(refused.reason, Reason::Unexplained);
    assert!(
        refused.detail.contains("inside other"),
        "{}",
        refused.detail
    );
    view.0.inside.clear();
    view.0.unread.push(0x9010);
    let resolutions = of(&view, &fact());
    let reasons = resolutions.refused_bounds().iter().map(|r| r.reason);
    assert_eq!(reasons.collect::<Vec<_>>(), [Reason::Unexplained]);
}

#[test]
fn a_member_whose_address_the_image_does_not_hold_is_no_target() {
    // `other` joins the waker's class and stays a function of the image, but
    // no relocation makes its address: no value can lead the call there.
    let mut fact = fact();
    fact.targets.push(target("other", waker()));
    let mut view = view();
    view.0.addresses.retain(|&(_, value)| value != at(OTHER));
    let resolutions = of(&view, &fact);
    let resolution = resolutions.get(at(SITE)).expect("the site is resolved");
    assert_eq!(resolution.targets, BTreeSet::from([WAKE, DROP].map(at)));
    assert!(reasons(&resolutions).is_empty());
}

/// A function of `core` its own vtable holds, as `{:?}` and `unwrap` bring
/// into an image.
fn with_method() -> taken::Fact {
    let mut fact = fact();
    fact.prebuilt.methods.push(archive::Method {
        symbol: "outlined".into(),
        method: "core::fmt::Write::write_str".into(),
    });
    fact
}

fn holding_method() -> (View, BTreeMap<Address<Image>, Offset>) {
    let mut view = view();
    view.0
        .functions
        .insert(at(OUTLINED), Vec::from(["outlined".to_owned()]));
    view.1.insert(at(OUTLINED), Offset::new(0x40));
    view.0.addresses.push((at(0x900c), at(OUTLINED)));
    view
}

#[test]
fn a_method_an_archive_s_vtable_holds_is_explained_in_data() {
    let resolutions = of(&holding_method(), &with_method());
    assert!(reasons(&resolutions).is_empty());
    assert!(resolutions.get(at(SITE)).is_some());
    // Without the archive's word for it the address stays a refusal.
    let resolutions = of(&holding_method(), &fact());
    assert_eq!(reasons(&resolutions), [Reason::Unexplained]);
}

#[test]
fn a_call_of_a_trait_method_reaches_the_archive_s_implementation() {
    // The class spells the trait by another path than the symbol does.
    let mut fact = with_method();
    fact.calls.push(Call {
        instance: "inner".into(),
        class: Class::Method {
            method: "core::fmt::public::Write::write_str".into(),
        },
    });
    let resolutions = of(&holding_method(), &fact);
    let refused = resolutions.refused_site(at(SITE)).expect("refused");
    assert_eq!(refused.reason, Reason::ClassBeyondWaker);
    assert!(refused.detail.contains("outlined"), "{}", refused.detail);
    // Another method of the trait does not reach it.
    fact.calls.last_mut().unwrap().class = Class::Method {
        method: "core::fmt::Write::write_char".into(),
    };
    assert!(
        of(&holding_method(), &fact)
            .refused_site(at(SITE))
            .is_none()
    );
}

#[test]
fn an_open_jump_no_call_explains_is_the_functions_own_match() {
    let mut fact = fact();
    fact.calls.clear();
    let mut view = view();
    // Without a table of its own the jump is a site nothing answers for.
    assert_eq!(reasons(&of(&view, &fact)), [Reason::NoClassMember]);
    view.0.switches.insert(at(SITE));
    let resolutions = of(&view, &fact);
    assert!(reasons(&resolutions).is_empty());
    assert!(resolutions.stays_inside(at(SITE)));
    // Where the function calls through a class with members, the jump may be
    // that call: it takes its targets.
    let resolutions = of(&view, &self::fact());
    assert!(!resolutions.stays_inside(at(SITE)));
    assert!(resolutions.get(at(SITE)).is_some());
}

#[test]
fn a_pointer_an_archive_makes_leaves_a_call_without_members_open() {
    // The function calls a pointer of a class nothing of ours is taken in,
    // and prebuilt code makes the address of a function of no known class:
    // the jump may be that call.
    let mut fact = with_archive(outlined(Vec::new(), Vec::new(), false));
    fact.edges.clear();
    fact.calls[0].instance = "poll".into();
    fact.calls[0].class = pointer("fn(u8)");
    fact.targets.retain(|target| target.symbol != "other");
    let mut view = view();
    view.0.switches.insert(at(SITE));
    view.0
        .functions
        .insert(at(OUTLINED), Vec::from(["outlined".to_owned()]));
    view.1.insert(at(OUTLINED), Offset::new(0x40));
    view.0.addresses.retain(|&(_, value)| value != at(OTHER));
    assert!(of(&view, &fact).stays_inside(at(SITE)));
    view.0.addresses.push((at(OUTLINED + 4), at(OTHER)));
    let resolutions = of(&view, &fact);
    assert!(!resolutions.stays_inside(at(SITE)));
    assert_eq!(reasons(&resolutions), [Reason::NoClassMember]);
    // Nor does a wake beside that call answer for it.
    fact.calls.push(Call {
        instance: "poll".into(),
        class: waker(),
    });
    let resolutions = of(&view, &fact);
    assert!(resolutions.get(at(SITE)).is_none());
    assert_eq!(reasons(&resolutions), [Reason::NoClassMember]);
}

#[test]
fn a_refusal_names_the_function_held_and_who_reads_its_holder() {
    // `other` stands in a table no fact explains, the table in a second one,
    // whose address `poll` makes.
    let mut fact = fact();
    fact.targets.retain(|target| target.symbol != "other");
    let mut view = view();
    view.0.data = BTreeMap::from([
        (at(0x9000), Vec::from([at(0xa004)])),
        (at(0xa000), Vec::from([at(POLL + 8)])),
    ]);
    let resolutions = of(&view, &fact);
    let [refused] = resolutions.refused_bounds() else {
        panic!("{resolutions:#?}");
    };
    assert_eq!(
        refused.detail,
        "other at 0x00000400, held at 0x00009008 in data that poll reads"
    );
}
