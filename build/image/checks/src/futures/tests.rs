use super::*;
use oer_build_image_report::copies::{Code, CopySite, Repeated};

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
    let futures = part(facts.clone(), Vec::new()).futures;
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
    // A pointer that states no size has none: its target's is not taken.
    let mut entries = entries();
    for entry in &mut entries {
        if entry.offset == 4 {
            entry.bytes = None;
        }
    }
    let futures = part(Facts::of(&entries), Vec::new()).futures;
    let members: Vec<&str> = futures
        .iter()
        .flat_map(|future| &future.waits)
        .flat_map(|wait| &wait.members)
        .map(|member| member.name.as_str())
        .collect();
    assert_eq!(members, ["readings", "__awaitee"]);
}

/// The entries of [`entries`] with `outer`'s awaited member of the type at `ty`, which
/// `more` adds, of 1 300 bytes.
fn awaiting(ty: usize, more: impl FnOnce(&mut Entries)) -> Future {
    let mut e = Entries(entries());
    for entry in &mut e.0 {
        if entry.offset == 17 {
            entry.ty = Some(ty);
        }
    }
    more(&mut e);
    part(Facts::of(&e.0), Vec::new())
        .futures
        .into_iter()
        .find(|future| future.name == "app::outer")
        .expect("outer")
}

#[test]
fn a_future_nested_in_a_value_is_not_its_holder_s_own_however_deep_it_lies() {
    // An enumeration of two variants, one with `inner` (1 200) and a word beside it, the
    // other with a word alone, behind a qualifier: of 1 300 bytes 1 200 are the future's.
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
    assert_eq!((raced.own(), raced.child), (2_800, 1_200));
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
    let futures = part(Facts::of(&e.0), Vec::new()).futures;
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
    let futures = part(Facts::of(&entries()), Vec::new());
    assert!(held(&futures, 2_700).is_ok(), "at the limit");
    let error = held(&futures, 2_699)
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
    let futures = part(Facts::of(&e.0), Vec::new()).futures;
    assert_eq!(
        futures
            .iter()
            .map(|future| future.name.as_str())
            .collect::<Vec<_>>(),
        ["app::serve<app::Endpoint<app::Usb, 0>>"]
    );
}
