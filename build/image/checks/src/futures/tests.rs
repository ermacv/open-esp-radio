use super::*;
use oer_build_image_report::copies::{Code, CopySite, Repeated};

/// The futures `facts` names, under the policy's limit.
fn read(facts: Facts) -> Futures {
    part(facts, Vec::new(), 512).expect("the futures are read")
}

/// Entries made by hand, each with its offset and depth.
struct Entries(Vec<Entry>);

impl Entries {
    fn add(&mut self, offset: usize, depth: isize, tag: Tag, set: impl FnOnce(&mut Entry)) {
        let mut entry = Entry {
            offset,
            depth,
            tag: Some(tag),
            ..Entry::default()
        };
        set(&mut entry);
        self.0.push(entry);
    }
}

/// A crate `app` with two futures: `outer`'s state holds `inner` across its
/// wait 0, with a vector of 2 692 bytes and a `&mut` of that vector, which
/// states no size of its own, as rustc's DWARF does; `inner` holds a word. `outer`'s
/// poll takes `Pin<&mut outer's state>`; `up` returns the vector.
fn entries() -> Vec<Entry> {
    let mut e = Entries(Vec::new());
    e.add(1, 1, Tag::Type, |x| {
        x.name = Some("u32".into());
        x.bytes = Some(4);
    });
    e.add(4, 1, Tag::Pointer, |x| {
        x.name = Some("&mut app::Readings".into());
        x.ty = Some(3);
        // What the walk reads for it on a 32-bit target.
        x.bytes = stated_bytes(Some(Tag::Pointer), None, 4);
    });
    e.add(2, 1, Tag::Namespace, |x| x.name = Some("app".into()));
    e.add(3, 2, Tag::Composite, |x| {
        x.name = Some("Readings".into());
        x.bytes = Some(2692);
    });
    // outer's namespace and state.
    e.add(10, 2, Tag::Namespace, |x| x.name = Some("outer".into()));
    e.add(11, 3, Tag::Composite, |x| {
        x.name = Some("{async_fn_env#0}".into());
        x.bytes = Some(4000);
    });
    e.add(12, 4, Tag::VariantPart, |_| {});
    e.add(13, 5, Tag::Variant, |_| {});
    e.add(14, 6, Tag::Member, |x| {
        x.name = Some("3".into());
        x.ty = Some(15);
        x.source = Some("src/app.rs:20".into());
    });
    e.add(15, 4, Tag::Composite, |x| {
        x.name = Some("Suspend0".into());
        x.bytes = Some(4000);
    });
    e.add(16, 5, Tag::Member, |x| {
        x.name = Some("readings".into());
        x.ty = Some(3);
    });
    e.add(17, 5, Tag::Member, |x| {
        x.name = Some("__awaitee".into());
        x.ty = Some(21);
    });
    e.add(18, 5, Tag::Member, |x| {
        x.name = Some("small".into());
        x.ty = Some(1);
    });
    e.add(19, 5, Tag::Member, |x| {
        x.name = Some("observer".into());
        x.ty = Some(4);
    });
    // inner's namespace and state.
    e.add(20, 2, Tag::Namespace, |x| x.name = Some("inner".into()));
    e.add(21, 3, Tag::Composite, |x| {
        x.name = Some("{async_fn_env#0}".into());
        x.bytes = Some(1200);
    });
    // The Pin of outer's state, and outer's poll.
    e.add(30, 1, Tag::Namespace, |x| x.name = Some("core".into()));
    e.add(31, 2, Tag::Namespace, |x| x.name = Some("pin".into()));
    e.add(32, 3, Tag::Composite, |x| {
        x.name = Some("Pin<&mut app::outer::{async_fn_env#0}>".into());
        x.bytes = Some(4);
    });
    // The poll's own result is made as large as the readings, so that a
    // copy in the poll itself is not read as the poll's result.
    e.add(40, 1, Tag::Subprogram, |x| {
        x.linkage = Some("app::outer::{closure#0}".into());
        x.ty = Some(3);
    });
    e.add(41, 2, Tag::Parameter, |x| x.ty = Some(32));
    // `up`, returning the readings.
    e.add(50, 1, Tag::Subprogram, |x| {
        x.linkage = Some("app::up".into());
        x.ty = Some(3);
    });
    e.0
}

#[test]
fn every_future_with_its_holder_and_its_waits_members_by_size() {
    let facts = Facts::of(&entries());
    let futures = read(facts.clone()).futures;
    let names: Vec<(&str, u64, Option<&str>)> = futures
        .iter()
        .map(|future| (future.name.as_str(), future.bytes, future.holder.as_deref()))
        .collect();
    assert_eq!(
        names,
        [
            ("app::outer", 4000, None),
            ("app::inner", 1200, Some("app::outer"))
        ]
    );
    let outer = futures.first().expect("outer");
    assert_eq!(
        outer.waits,
        [Wait {
            number: 0,
            source: Some("src/app.rs:20".into()),
            // The readings, the word and the reference; the future it waits for is not
            // its own.
            own: 2_700,
            unseen: 0,
            members: vec![
                Member {
                    name: "readings".into(),
                    ty: "app::Readings".into(),
                    bytes: 2692
                },
                Member {
                    name: "__awaitee".into(),
                    ty: "app::inner::{async_fn_env#0}".into(),
                    bytes: 1200
                },
            ],
        }],
        "the word and the reference, of 4 bytes each, are below the members' size"
    );
    assert_eq!(
        facts
            .polls
            .get("app::outer::{closure#0}")
            .map(String::as_str),
        Some("app::outer")
    );
    assert_eq!(
        facts.returns.get("app::up"),
        Some(&("app::Readings".to_owned(), 2692))
    );
}

#[test]
fn a_pointer_is_its_address_size_where_it_states_no_size_and_never_its_target() {
    assert_eq!(stated_bytes(Some(Tag::Pointer), None, 4), Some(4));
    assert_eq!(stated_bytes(Some(Tag::Pointer), Some(8), 4), Some(8));
    assert_eq!(stated_bytes(Some(Tag::Type), None, 4), None);
    // A pointer that states no size has none, its target's is not taken: no figure.
    let mut entries = entries();
    for entry in &mut entries {
        if entry.offset == 4 {
            entry.bytes = None;
        }
    }
    let refused = part(Facts::of(&entries), Vec::new(), 512)
        .expect_err("a member without a size")
        .to_string();
    assert!(
        refused.contains("app::outer, wait 0: the size of `observer`"),
        "{refused}"
    );
}

/// `outer` of [`entries`], of 9 000 bytes, with its awaited member of the type at `ty`,
/// which `more` adds.
fn awaiting(ty: usize, more: impl FnOnce(&mut Entries)) -> Future {
    let mut e = Entries(entries());
    for entry in &mut e.0 {
        if entry.offset == 17 {
            entry.ty = Some(ty);
        }
        if entry.offset == 11 {
            entry.bytes = Some(9_000);
        }
    }
    more(&mut e);
    read(Facts::of(&e.0))
        .futures
        .into_iter()
        .find(|future| future.name == "app::outer")
        .expect("outer")
}

#[test]
fn a_future_nested_in_a_value_is_not_its_holder_s_own_however_deep_it_lies() {
    // An enumeration of two variants, one with `inner` (1 200) and a word beside it, the
    // other with a word alone, behind a qualifier: the larger variant's own is a word.
    let raced = awaiting(69, |e| {
        e.add(60, 1, Tag::Composite, |x| {
            x.name = Some("Either".into());
            x.bytes = Some(1_300);
        });
        e.add(61, 2, Tag::VariantPart, |_| {});
        e.add(62, 3, Tag::Variant, |_| {});
        e.add(63, 4, Tag::Member, |x| x.ty = Some(66));
        e.add(64, 3, Tag::Variant, |_| {});
        e.add(65, 4, Tag::Member, |x| x.ty = Some(1));
        e.add(66, 1, Tag::Composite, |x| {
            x.name = Some("Left".into());
            x.bytes = Some(1_204);
        });
        e.add(67, 2, Tag::Member, |x| x.ty = Some(21));
        e.add(68, 2, Tag::Member, |x| x.ty = Some(1));
        e.add(69, 1, Tag::Type, |x| x.ty = Some(60));
    });
    assert_eq!((raced.own(), raced.child), (2_704, 1_200));
    // Two of it in an array, and a word.
    let several = awaiting(70, |e| {
        e.add(70, 1, Tag::Array, |x| x.ty = Some(21));
        e.add(71, 2, Tag::Subrange, |x| x.count = Some(2));
    });
    assert_eq!((several.own(), several.child), (2_700, 1_200));
    // Behind a pointer it lies elsewhere: the pointer is the holder's own.
    let pinned = awaiting(80, |e| {
        e.add(80, 1, Tag::Pointer, |x| {
            x.ty = Some(21);
            x.bytes = Some(4);
        });
    });
    assert_eq!((pinned.own(), pinned.child), (2_704, 0));
}

#[test]
fn of_an_enumeration_the_variant_with_the_most_of_its_own_counts() {
    // `inner` alone in one variant, the readings in the other.
    let raced = awaiting(60, |e| {
        e.add(60, 1, Tag::Composite, |x| {
            x.name = Some("Either".into());
            x.bytes = Some(2_696);
        });
        e.add(61, 2, Tag::VariantPart, |_| {});
        e.add(62, 3, Tag::Variant, |_| {});
        e.add(63, 4, Tag::Member, |x| x.ty = Some(21));
        e.add(64, 3, Tag::Variant, |_| {});
        e.add(65, 4, Tag::Member, |x| x.ty = Some(3));
    });
    assert_eq!((raced.own(), raced.child), (2_700 + 2_692, 1_200));
}

#[test]
fn an_array_of_arrays_has_the_elements_of_every_dimension() {
    // `[[u32; 384]; 4]`: 6 144 octets, whether the inner array states its size or not.
    for stated in [None, Some(1_536)] {
        let rounds = awaiting(72, |e| {
            e.add(70, 1, Tag::Array, |x| {
                x.ty = Some(1);
                x.bytes = stated;
            });
            e.add(71, 2, Tag::Subrange, |x| x.count = Some(384));
            e.add(72, 1, Tag::Array, |x| x.ty = Some(70));
            e.add(73, 2, Tag::Subrange, |x| x.count = Some(4));
        });
        assert_eq!(rounds.own(), 2_700 + 6_144);
        let member = rounds
            .waits
            .iter()
            .flat_map(|wait| &wait.members)
            .find(|member| member.name == "__awaitee")
            .expect("the array");
        assert_eq!(member.ty, "[[u32; 384]; 4]");
    }
}

/// `app::kept`, of `bytes`: it captured `held`, a value of 300 octets at 0, and its one
/// wait lists `listed`, each a name, the octets of its type (300, 4 or 2 000) and its place.
fn captured(bytes: u64, listed: &[(&str, u64, u64)]) -> Facts {
    let mut e = Entries(Vec::new());
    let ty = |octets: u64| usize::try_from(octets).ok();
    for octets in [300, 4, 2_000] {
        e.add(ty(octets).unwrap_or_default(), 1, Tag::Type, |x| {
            x.name = Some(format!("octets {octets}"));
            x.bytes = Some(octets);
        });
    }
    e.add(5_000, 1, Tag::Namespace, |x| x.name = Some("app".into()));
    e.add(5_001, 2, Tag::Namespace, |x| x.name = Some("kept".into()));
    e.add(5_002, 3, Tag::Composite, |x| {
        x.name = Some("{async_fn_env#0}".into());
        x.bytes = Some(bytes);
    });
    e.add(5_003, 4, Tag::VariantPart, |_| {});
    for (at, state) in [(5_004, 5_100), (5_006, 5_200)] {
        e.add(at, 5, Tag::Variant, |_| {});
        e.add(at + 1, 6, Tag::Member, |x| x.ty = Some(state));
    }
    e.add(5_100, 4, Tag::Composite, |x| {
        x.name = Some("Unresumed".into());
    });
    e.add(5_101, 5, Tag::Member, |x| {
        x.name = Some("held".into());
        x.ty = ty(300);
        x.at = Some(0);
    });
    e.add(5_200, 4, Tag::Composite, |x| {
        x.name = Some("Suspend0".into());
    });
    for (offset, &(name, octets, at)) in (5_201..).zip(listed) {
        e.add(offset, 5, Tag::Member, |x| {
            x.name = Some(name.into());
            x.ty = ty(octets);
            x.at = Some(at);
        });
    }
    Facts::of(&e.0)
}

/// What the one future of `facts` has of its own, and its members that nothing tells of.
fn own_and_unseen(facts: Facts) -> (u64, u32) {
    let futures = read(facts).futures;
    let wait = futures
        .iter()
        .flat_map(|future| &future.waits)
        .next()
        .expect("the wait");
    (wait.own, wait.unseen)
}

#[test]
fn a_captured_argument_is_counted_once_and_by_itself_beside_a_local_of_its_name() {
    // The wait lists the argument alone.
    assert_eq!(own_and_unseen(captured(328, &[("held", 300, 0)])), (300, 0));
    // A small local of its name: the compiler gives the local twice, and the argument's
    // 300 octets are read from what was captured.
    let small = [("held", 4, 300), ("held", 4, 300)];
    assert_eq!(own_and_unseen(captured(328, &small)), (304, 0));
    // A large one: counted once, not twice.
    let large = [("held", 2_000, 300), ("held", 2_000, 300)];
    assert_eq!(own_and_unseen(captured(2_304, &large)), (2_300, 0));
    // The argument itself given twice stands for a local that nothing tells of, and so
    // does the second of two locals of one name.
    let hidden = [("held", 300, 0), ("held", 300, 0)];
    assert_eq!(own_and_unseen(captured(328, &hidden)), (300, 1));
    let locals = [("held", 300, 0), ("word", 4, 300), ("word", 4, 300)];
    assert_eq!(own_and_unseen(captured(328, &locals)), (304, 1));
}

#[test]
fn what_cannot_be_read_is_refused_and_no_figure() {
    let refused = |facts: Facts| {
        part(facts, Vec::new(), 512)
            .expect_err("no figure")
            .to_string()
    };
    // A wait's members are more than their future.
    let more = refused(captured(303, &[("word", 4, 300)]));
    assert!(
        more.contains("app::kept, wait 0: its members have 304 bytes of a future of 303"),
        "{more}"
    );
    // No debug information, and futures without a wait.
    assert!(refused(Facts::of(&[])).contains("names no wait of a future"));
    let waitless: Vec<Entry> = entries()
        .into_iter()
        .filter(|entry| entry.offset >= 20)
        .collect();
    assert!(refused(Facts::of(&waitless)).contains("names no wait of a future"));
}

#[test]
fn a_linked_program_s_futures_are_read_and_one_without_them_is_refused() {
    let futures = include_bytes!("../../fixtures/type-identities/fixture.elf");
    let mut own: Vec<u64> = read(Facts::of(&walk(futures, "/").expect("the entries")))
        .futures
        .iter()
        .map(Future::own)
        .filter(|own| *own >= 256)
        .collect();
    own.sort_unstable();
    assert_eq!(own, [256, 320], "an array of each length across the wait");
    let without = include_bytes!("../../fixtures/cached-callee/fixture.elf");
    let entries = walk(without, "/").expect("the entries");
    assert!(part(Facts::of(&entries), Vec::new(), 512).is_err());
}

#[test]
fn a_future_held_inside_another_value_lies_in_that_value_s_holder() {
    let mut e = Entries(entries());
    for entry in &mut e.0 {
        if entry.offset == 17 {
            entry.ty = Some(60);
        }
    }
    e.add(60, 1, Tag::Composite, |x| {
        x.name = Some("Kept".into());
        x.bytes = Some(1_200);
    });
    e.add(61, 2, Tag::Member, |x| x.ty = Some(21));
    let futures = read(Facts::of(&e.0)).futures;
    let inner = futures
        .iter()
        .find(|future| future.name == "app::inner")
        .expect("inner");
    assert_eq!(inner.holder.as_deref(), Some("app::outer"));
}

#[test]
fn an_async_closure_s_body_is_a_future_like_any_other() {
    assert_eq!(
        future_kind("{async_closure_env#0}<app::Port>"),
        Some(Kind::AsyncClosure)
    );
    assert_eq!(future_kind("{closure_env#0}"), None);
}

#[test]
fn a_file_s_index_is_a_number() {
    assert_eq!(number(gimli::AttributeValue::FileIndex(3)), Some(3));
}

#[test]
fn a_future_that_holds_more_of_its_own_than_the_limit_is_refused_with_its_wait_and_members() {
    let under = |limit| part(Facts::of(&entries()), Vec::new(), limit).expect("the futures");
    assert!(held(&under(2_700)).is_ok(), "at the limit");
    let error = held(&under(2_699))
        .expect_err("one octet above")
        .to_string();
    assert!(
        error.contains("2700 bytes in app::outer at src/app.rs:20"),
        "{error}"
    );
    assert!(error.contains("readings 2692 (app::Readings)"), "{error}");
    assert!(!error.contains("in app::inner"), "{error}");
}

/// Inline chains by site, held in memory.
struct Chains(BTreeMap<u32, Frames>);

impl Chain for Chains {
    fn chain(&self, address: u32) -> Frames {
        self.0.get(&address).cloned().unwrap_or_default()
    }
}

fn frame(function: &str, line: &str) -> (Option<String>, Option<String>) {
    (Some(function.to_owned()), Some(line.to_owned()))
}

fn site(at: u32, bytes: u32) -> CopySite {
    CopySite {
        site: at,
        returns: None,
        entry: "memcpy".into(),
        caller: Code {
            name: "app::poll_apart::<app::outer::{closure#0}>".into(),
            address: 0,
            size: 0,
        },
        bytes: Some(bytes),
        source: Vec::new(),
        roots: Vec::new(),
        repeated: Repeated::No,
        hot: None,
    }
}

#[test]
fn a_copy_in_a_poll_is_a_value_returned_by_value_a_future_or_unnamed() {
    let facts = Facts::of(&entries());
    let copies = Copies {
        entries: Vec::new(),
        roots: None,
        limit: 512,
        sites: vec![
            // `up`'s result, inlined into outer's poll.
            site(1, 2692),
            // A copy of inner's size in outer's poll.
            site(2, 1200),
            // A copy of another size in outer's poll.
            site(3, 3000),
            // A copy outside any poll.
            site(4, 2692),
            // A copy below the size listed.
            site(5, 1000),
            // In outer's poll itself, of the readings' size: no function
            // inlined into the poll returns it.
            site(6, 2692),
            // `up` inlined into the poll, but a copy of another size than
            // its result.
            site(7, 2000),
            // Exactly the size listed.
            site(8, 1024),
        ],
        paths: Vec::new(),
    };
    let poll = frame("app::outer::{closure#0}", "/root/src/app.rs:30");
    let chains = Chains(BTreeMap::from([
        (
            1,
            vec![frame("app::up", "/root/src/up.rs:310"), poll.clone()],
        ),
        (2, vec![poll.clone()]),
        (
            3,
            vec![frame("app::helper", "/root/src/h.rs:1"), poll.clone()],
        ),
        (
            4,
            vec![
                frame("app::up", "/root/src/up.rs:310"),
                frame("app::main", "/root/src/main.rs:5"),
            ],
        ),
        (5, vec![poll.clone()]),
        (6, vec![poll.clone()]),
        (
            7,
            vec![frame("app::up", "/root/src/up.rs:300"), poll.clone()],
        ),
        (8, vec![poll]),
    ]));
    let read: Vec<(u32, u64, Reading)> = values(&facts, &copies, &chains, "/root/")
        .into_iter()
        .map(|value| (value.site, value.bytes, value.reading))
        .collect();
    assert_eq!(
        read,
        [
            (3, 3000, Reading::Unnamed),
            (
                1,
                2692,
                Reading::Returned {
                    function: "app::up".into(),
                    ty: "app::Readings".into()
                }
            ),
            (6, 2692, Reading::Unnamed),
            (7, 2000, Reading::Unnamed),
            (
                2,
                1200,
                Reading::Future {
                    futures: vec!["app::inner".into()]
                }
            ),
            (8, 1024, Reading::Unnamed),
        ]
    );
    let first = values(&facts, &copies, &chains, "/root/");
    let up = first
        .iter()
        .find(|value| value.site == 1)
        .expect("up's copy");
    assert_eq!(up.poll, "app::outer");
    assert_eq!(up.source, ["src/up.rs:310", "src/app.rs:30"]);
}

#[test]
fn a_name_loses_its_crates_disambiguators() {
    assert_eq!(plain("core[1a2b]::task::Waker"), "core::task::Waker");
}

#[test]
fn a_generic_future_is_named_by_its_function_with_its_arguments() {
    let mut e = Entries(Vec::new());
    e.add(1, 1, Tag::Namespace, |x| x.name = Some("app".into()));
    e.add(2, 2, Tag::Namespace, |x| x.name = Some("serve".into()));
    e.add(3, 3, Tag::Composite, |x| {
        x.name = Some("{async_fn_env#0}<app::Endpoint<app::Usb, 0>>".into());
        x.bytes = Some(3400);
    });
    let facts = Facts::of(&e.0);
    assert_eq!(
        facts
            .futures
            .values()
            .map(|future| future.name.as_str())
            .collect::<Vec<_>>(),
        ["app::serve<app::Endpoint<app::Usb, 0>>"]
    );
}
