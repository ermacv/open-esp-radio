use super::*;
use crate::stack::Image;
use crate::stack::tests::{Code, LOAD_RA, RET, SAVE_RA, SP_DOWN_16, SP_UP_16, TEXT, call, image};

const LARGE: u32 = TEXT;
const SMALL: u32 = LARGE + 28;
const VARIABLE: u32 = SMALL + 28;
const MEMCPY: u32 = VARIABLE + 28;

/// `addi a2, zero, bytes`.
fn li_a2(bytes: u32) -> u32 {
    (bytes << 20) | (12 << 7) | 0x13
}

/// A function of 28 bytes at `at` that runs `set` and calls `target`.
fn caller(name: &'static str, at: u32, set: u32, target: u32) -> Code {
    Code {
        name,
        words: vec![
            SP_DOWN_16,
            SAVE_RA,
            set,
            call(at + 12, target),
            LOAD_RA,
            SP_UP_16,
            RET,
        ],
        frame: Some(16),
    }
}

/// A function of 24 bytes at `at` that calls `target`.
fn root_code(name: &'static str, at: u32, target: u32) -> Code {
    Code {
        name,
        words: vec![
            SP_DOWN_16,
            SAVE_RA,
            call(at + 8, target),
            LOAD_RA,
            SP_UP_16,
            RET,
        ],
        frame: Some(16),
    }
}

/// No source: every site is named by its caller alone.
struct Nowhere;
impl Locate for Nowhere {
    fn locate(&self, _: Address<oer_portable_values_address_space::Image>) -> Vec<String> {
        Vec::new()
    }
}

/// The root `label` at `entry`, over the functions its bound reaches.
fn root(image: &Image, label: &str, entry: u32) -> Root {
    let bound = image
        .analysis
        .bound_with(Address::new(entry), &image.resolutions)
        .unwrap();
    Root::of(label, false, &image.analysis, &image.names, &bound.reached)
}

#[test]
fn constant_and_variable_copies_are_reported_by_size_and_caller() {
    // `addi a2, a0, 0`: the size the caller was given.
    const A2_FROM_A0: u32 = (10 << 15) | (12 << 7) | 0x13;
    let program = [
        caller("oer_station::poll_action", LARGE, li_a2(1240), MEMCPY),
        caller("oer_driver::poll", SMALL, li_a2(64), MEMCPY),
        caller("oer_net::copy_payload", VARIABLE, A2_FROM_A0, MEMCPY),
        Code {
            name: "compiler_builtins::mem::memcpy",
            words: vec![RET],
            frame: Some(0),
        },
    ];
    let image = image(&program, &[]);
    let sites = sites(&image, &[], None);
    let sizes: Vec<(String, Option<u32>)> = sites
        .iter()
        .map(|site| {
            (
                image.names.label(site.caller).unwrap().to_owned(),
                site.bytes.map(Offset::get),
            )
        })
        .collect();
    assert_eq!(
        sizes,
        [
            ("oer_station::poll_action".to_owned(), Some(1240)),
            ("oer_driver::poll".to_owned(), Some(64)),
            ("oer_net::copy_payload".to_owned(), None),
        ]
    );
    let report = copies(&image, &sites, &Nowhere, Path::new("/root"), None)
        .unwrap()
        .render();
    assert!(
        report.contains("constant >= 512 B\t1 (1240 B in all)"),
        "{report}"
    );
    assert!(report.contains("constant < 512 B\t1"), "{report}");
    assert!(report.contains("\nvariable\t1"), "{report}");
    assert!(report.contains("\nroots: not analysed"), "{report}");
    assert!(
        report.contains("1240\t0x0000100c\toer_station::poll_action\t?\t"),
        "{report}"
    );
    assert!(
        !report.contains("\t0x00001028\toer_driver::poll"),
        "{report}"
    );
    assert!(report.contains("1\toer_net::copy_payload\t?"), "{report}");
}

/// Two roots: `hart0-P2` reaches one copy, the task root another;
/// `unreached` copies too, but no root reaches it.
fn two_roots() -> (Image, Vec<Root>) {
    const ROOT_IRQ: u32 = TEXT;
    const ROOT_TASK: u32 = ROOT_IRQ + 24;
    const LARGE: u32 = ROOT_TASK + 24;
    const SMALL: u32 = LARGE + 28;
    const UNREACHED: u32 = SMALL + 28;
    const MEMMOVE: u32 = UNREACHED + 28;
    let image = image(
        &[
            root_code("irq_root", ROOT_IRQ, LARGE),
            root_code("task_root", ROOT_TASK, SMALL),
            caller("oer_station::poll_action", LARGE, li_a2(1240), MEMMOVE),
            caller("oer_driver::poll", SMALL, li_a2(640), MEMMOVE),
            caller("oer_driver::unreached", UNREACHED, li_a2(2000), MEMMOVE),
            Code {
                name: "memmove",
                words: vec![RET],
                frame: Some(0),
            },
        ],
        &[],
    );
    let roots = vec![
        root(&image, "hart0-P2", ROOT_IRQ),
        root(&image, "hart0 task", ROOT_TASK),
    ];
    (image, roots)
}

#[test]
fn each_site_and_each_root_s_totals_name_the_roots_that_reach_it() {
    let (image, roots) = two_roots();
    let sites = sites(&image, &[], Some(&roots));
    assert_eq!(sites.len(), 3);
    let report = copies(&image, &sites, &Nowhere, Path::new("/root"), Some(&roots))
        .unwrap()
        .render();
    assert!(
        report.contains("\t0x0000103c\toer_station::poll_action\thart0-P2\t"),
        "{report}"
    );
    assert!(
        report.contains("\t0x00001058\toer_driver::poll\thart0 task\t"),
        "{report}"
    );
    assert!(
        report.contains("\t0x00001074\toer_driver::unreached\t-\t"),
        "{report}"
    );
    assert!(report.contains("\nhart0-P2\t1\t1\t1240\t0\n"), "{report}");
    assert!(report.contains("\nhart0 task\t1\t1\t640\t0\n"), "{report}");
    assert!(report.contains("\n-\t1\t1\t2000\t0\n"), "{report}");
}

#[test]
fn a_root_s_longest_path_names_its_copies_and_how_often_it_passes_them() {
    let (image, roots) = two_roots();
    let sites = sites(&image, &[], Some(&roots));
    let mut found = copies(&image, &sites, &Nowhere, Path::new("/root"), Some(&roots)).unwrap();
    let entry = |name: &str| image.symbol(name).unwrap();
    found.paths = paths(
        &image,
        &sites,
        &[
            ("hart0-P2".to_owned(), entry("irq_root")),
            ("T0".to_owned(), entry("task_root")),
            ("T1".to_owned(), entry("memmove")),
        ],
    );
    let on_paths: Vec<(String, Option<u32>, String, u64)> = found
        .on_paths()
        .into_iter()
        .map(|(copy, passes)| (copy.root.to_owned(), copy.bytes, copy.caller, passes))
        .collect();
    // The copy that no root reaches lies on no path.
    assert_eq!(
        on_paths,
        [
            ("T0".to_owned(), Some(640), "oer_driver::poll".to_owned(), 1),
            (
                "hart0-P2".to_owned(),
                Some(1240),
                "oer_station::poll_action".to_owned(),
                1
            ),
        ]
    );
    let report = found.render();
    assert!(
        report.contains("\nhart0-P2: 1 passes, 1240 B of a known size"),
        "{report}"
    );
    assert!(report.contains("\nT1: 0 passes, 0 B"), "{report}");
    assert!(report.contains("\n1\t640\toer_driver::poll\t"), "{report}");
}

#[test]
fn the_machine_readable_sites_hold_return_addresses_code_ranges_and_roots() {
    let (image, roots) = two_roots();
    let sites = sites(&image, &[], Some(&roots));
    let copies = copies(&image, &sites, &Nowhere, Path::new("/root"), Some(&roots)).unwrap();
    assert_eq!(
        copies.roots.as_deref(),
        Some(&["hart0-P2".to_owned(), "hart0 task".to_owned()][..])
    );
    let memmove = image.symbol("memmove").unwrap();
    assert_eq!(
        copies.entries,
        [oer_build_image_report::copies::Code {
            name: "memmove".to_owned(),
            address: memmove.get(),
            size: 4,
        }]
    );
    let large = &copies.sites[0];
    assert_eq!(large.caller.name, "oer_station::poll_action");
    assert_eq!((large.caller.address, large.caller.size), (TEXT + 48, 28));
    let caller = large.caller.address..large.caller.address + large.caller.size;
    assert!(caller.contains(&large.site) && !caller.contains(&(TEXT + 76)));
    // A `jal` of four bytes returns past itself.
    assert_eq!(large.returns, Some(large.site + 4));
    assert_eq!((large.entry.as_str(), large.bytes), ("memmove", Some(1240)));
    assert_eq!(large.roots, ["hart0-P2"]);
    assert!(copies.sites[2].roots.is_empty());
}

#[test]
fn copy_entries_are_the_builtins_and_their_c_symbols() {
    for name in [
        "memcpy",
        "memmove",
        "compiler_builtins::mem::memcpy",
        "compiler_builtins::mem::memcpy::h0123456789abcdef",
    ] {
        assert!(copy_entry(name), "{name}");
    }
    for name in [
        "memset",
        "core::ptr::copy_nonoverlapping",
        "oer_net::memcpy_like",
    ] {
        assert!(!copy_entry(name), "{name}");
    }
}

#[test]
fn an_instruction_longer_than_32_bits_has_no_length() {
    // The first byte of a 48-bit encoding (`011111`), a 32-bit `nop`, a
    // 16-bit `c.nop` and a `ret`.
    let image = image(
        &[Code {
            name: "lengths",
            words: vec![0x0000_001f, 0x0000_0013, 0x0000_0001, RET],
            frame: Some(0),
        }],
        &[],
    );
    let elf = oer_analysis_elf::Executable::read(&image.elf).unwrap();
    assert_eq!(instruction_length(&elf, Address::new(TEXT)), None);
    assert_eq!(instruction_length(&elf, Address::new(TEXT + 4)), Some(4));
    assert_eq!(instruction_length(&elf, Address::new(TEXT + 8)), Some(2));
}

#[test]
fn a_copy_entry_behind_an_alias_that_sorts_first_is_still_one() {
    let program = [
        caller("oer_driver::poll", LARGE, li_a2(64), SMALL),
        Code {
            name: "compiler_builtins::mem::memcpy",
            words: vec![RET],
            frame: Some(0),
        },
    ];
    let image = crate::stack::tests::from_bytes(crate::stack::tests::executable_with_aliases(
        TEXT,
        &program,
        &[],
        &[("aaa_shared_body", "compiler_builtins::mem::memcpy")],
    ));
    // The case: the report's label is the alias, not the entry's name.
    assert_eq!(
        image.names.label(Address::new(SMALL)),
        Some("aaa_shared_body")
    );
    let sites = sites(&image, &[], None);
    assert_eq!(
        sites
            .iter()
            .map(|site| (
                site.caller.get(),
                site.entry.get(),
                site.bytes.map(Offset::get)
            ))
            .collect::<Vec<_>>(),
        [(LARGE, SMALL, Some(64))]
    );
}

/// `bne a0, zero` at `from` to `to`.
fn bne_a0(from: u32, to: u32) -> u32 {
    let offset = to.wrapping_sub(from);
    let bit = |n: u32| (offset >> n) & 1;
    (bit(12) << 31)
        | (((offset >> 5) & 0x3f) << 25)
        | (10 << 15)
        | (1 << 12)
        | (((offset >> 1) & 0xf) << 8)
        | (bit(11) << 7)
        | 0x63
}

/// `jalr zero, 0(a0)`: a jump to where the caller's first argument points.
const JUMP_A0: u32 = (10 << 15) | 0x67;

fn memcpy() -> Code {
    Code {
        name: "compiler_builtins::mem::memcpy",
        words: vec![RET],
        frame: Some(0),
    }
}

/// A function of 28 bytes at `at` that calls `target` at `at + 8` while
/// `a0` is not zero.
fn looping(name: &'static str, at: u32, target: u32) -> Code {
    Code {
        name,
        words: vec![
            SP_DOWN_16,
            SAVE_RA,
            call(at + 8, target),
            bne_a0(at + 12, at + 8),
            LOAD_RA,
            SP_UP_16,
            RET,
        ],
        frame: Some(16),
    }
}

/// The one site's marks of `program`, the hot code being `hot`.
fn marks(program: &[Code], hot: &[(u32, u32)]) -> (Repeated, Option<Hot>) {
    let image = image(program, &[]);
    let hot: Vec<_> = hot
        .iter()
        .map(|&(start, end)| (Address::new(start), Address::new(end)))
        .collect();
    let sites = sites(&image, &hot, None);
    let [site] = &sites[..] else {
        panic!("one site: {sites:?}")
    };
    (site.repeated, site.hot)
}

#[test]
fn a_copy_in_a_loop_of_its_own_function_is_repeated_there() {
    // 300 bytes copied at +12, while `a0` is not zero (+16 back to +12).
    let program = [
        Code {
            name: "book",
            words: vec![
                SP_DOWN_16,
                SAVE_RA,
                li_a2(300),
                call(TEXT + 12, TEXT + 32),
                bne_a0(TEXT + 16, TEXT + 12),
                LOAD_RA,
                SP_UP_16,
                RET,
            ],
            frame: Some(16),
        },
        memcpy(),
    ];
    assert_eq!(
        marks(&program, &[]),
        (
            Repeated::Yes {
                function: Address::new(TEXT),
                head: Address::new(TEXT + 12),
                calls: 0
            },
            None
        )
    );
}

#[test]
fn a_copy_called_from_a_loop_two_calls_above_names_that_loop() {
    const WAIT: u32 = TEXT;
    const POLL: u32 = WAIT + 28;
    const BOOK: u32 = POLL + 24;
    const MEMCPY: u32 = BOOK + 28;
    let program = [
        looping("wait", WAIT, POLL),
        root_code("poll", POLL, BOOK),
        caller("book", BOOK, li_a2(300), MEMCPY),
        memcpy(),
    ];
    assert_eq!(
        marks(&program, &[]).0,
        Repeated::Yes {
            function: Address::new(WAIT),
            head: Address::new(WAIT + 8),
            calls: 2
        }
    );
    // Hot: the nearest function in the hot code, here the middle one.
    assert_eq!(
        marks(&program, &[(POLL, BOOK)]).1,
        Some(Hot {
            function: Address::new(POLL),
            calls: 1
        })
    );
    assert_eq!(
        marks(&program, &[(BOOK, MEMCPY)]).1,
        Some(Hot {
            function: Address::new(BOOK),
            calls: 0
        })
    );
}

#[test]
fn a_copy_reached_only_outside_loops_is_not_repeated() {
    const ROOT: u32 = TEXT;
    const BOOK: u32 = ROOT + 24;
    const MEMCPY: u32 = BOOK + 28;
    let program = [
        root_code("once", ROOT, BOOK),
        caller("book", BOOK, li_a2(300), MEMCPY),
        memcpy(),
    ];
    assert_eq!(marks(&program, &[]), (Repeated::No, None));
}

#[test]
fn a_way_through_a_jump_not_followed_is_unknown_not_no() {
    // `dispatch` calls `book`, then jumps where `a0` points: its graph
    // may lack the edge that closes a loop around the call.
    const DISPATCH: u32 = TEXT;
    const BOOK: u32 = DISPATCH + 24;
    const MEMCPY: u32 = BOOK + 28;
    let program = [
        Code {
            name: "dispatch",
            words: vec![
                SP_DOWN_16,
                SAVE_RA,
                call(DISPATCH + 8, BOOK),
                LOAD_RA,
                SP_UP_16,
                JUMP_A0,
            ],
            frame: Some(16),
        },
        caller("book", BOOK, li_a2(300), MEMCPY),
        memcpy(),
    ];
    assert_eq!(
        marks(&program, &[]).0,
        Repeated::Unknown {
            function: Address::new(DISPATCH),
            calls: 1
        }
    );
}

#[test]
fn the_report_lists_the_copies_one_call_below_a_loop_whatever_their_size_from_64_bytes() {
    const WAIT: u32 = TEXT;
    const SMALL_BOOK: u32 = WAIT + 28;
    const MEMCPY: u32 = SMALL_BOOK + 28;
    let program = [
        looping("wait", WAIT, SMALL_BOOK),
        caller("small_book", SMALL_BOOK, li_a2(300), MEMCPY),
        memcpy(),
    ];
    let image = image(&program, &[]);
    let sites = sites(&image, &[], None);
    let report = copies(&image, &sites, &Nowhere, Path::new("/root"), None)
        .unwrap()
        .render();
    assert!(
        report.contains("300\t0x00001028\tsmall_book\tloop wait@0x00001008 +1\t-\t?\t"),
        "{report}"
    );
    let copies = copies(&image, &sites, &Nowhere, Path::new("/root"), None).unwrap();
    let json = serde_json::to_value(&copies.sites[0]).unwrap();
    assert_eq!(
        (&json["repeated"], &json["hot"]),
        (
            &serde_json::json!({
                "kind": "yes",
                "function": { "name": "wait", "address": WAIT },
                "head": WAIT + 8,
                "calls": 1
            }),
            &serde_json::Value::Null
        )
    );
}

#[test]
fn a_copy_two_calls_below_its_nearest_loop_is_marked_but_not_listed() {
    const WAIT: u32 = TEXT;
    const POLL: u32 = WAIT + 28;
    const BOOK: u32 = POLL + 24;
    const MEMCPY: u32 = BOOK + 28;
    let program = [
        looping("wait", WAIT, POLL),
        root_code("poll", POLL, BOOK),
        caller("book", BOOK, li_a2(300), MEMCPY),
        memcpy(),
    ];
    let image = image(&program, &[]);
    let cold = sites(&image, &[], None);
    assert!(matches!(
        cold[..],
        [Site {
            repeated: Repeated::Yes { calls: 2, .. },
            ..
        }]
    ));
    let report = copies(&image, &cold, &Nowhere, Path::new("/root"), None)
        .unwrap()
        .render();
    assert!(!report.contains("\tbook\tloop"), "{report}");
    // Hot one call above: listed.
    let hot = sites(&image, &[(Address::new(POLL), Address::new(BOOK))], None);
    let report = copies(&image, &hot, &Nowhere, Path::new("/root"), None)
        .unwrap()
        .render();
    assert!(
        report.contains("\tbook\tloop wait@0x00001008 +2\thot poll +1\t"),
        "{report}"
    );
}

/// A site of `bytes` in `caller`, reached from `roots`.
/// A tail jump keeps its caller's arguments, and its size is as constant as a call's.
#[test]
fn a_copy_that_ends_its_function_has_its_size() {
    // `jal zero, target`.
    let jump = |at, target| call(at, target) & !(0x1f << 7);
    let program = [
        Code {
            name: "oer_driver::moved",
            words: vec![li_a2(1240), jump(LARGE + 4, SMALL)],
            frame: Some(0),
        },
        Code {
            name: "between",
            words: vec![RET; 5],
            frame: Some(0),
        },
        Code {
            name: "memcpy",
            words: vec![RET],
            frame: Some(0),
        },
    ];
    let image = image(&program, &[]);
    let found: Vec<_> = sites(&image, &[], None)
        .into_iter()
        .map(|site| (site.bytes.map(Offset::get), site.tail))
        .collect();
    assert_eq!(found, [(Some(1240), true)]);
}

fn recorded_site(caller: &str, bytes: Option<u32>, roots: &[&str]) -> recorded::CopySite {
    recorded::CopySite {
        site: 0x5000_0010,
        returns: None,
        entry: "memcpy".into(),
        caller: recorded::Code {
            name: caller.into(),
            address: 0x5000_0000,
            size: 0x40,
        },
        bytes,
        source: vec!["library.rs:7".into(), "image.rs:3".into()],
        roots: roots.iter().map(|root| (*root).to_owned()).collect(),
        repeated: recorded::Repeated::No,
        hot: None,
    }
}

/// Held to 2 048 octets, and to 512 where a level of hart 0 reaches.
fn held_to_limits(sites: Vec<recorded::CopySite>) -> Result<()> {
    held(
        &recorded::Copies {
            entries: Vec::new(),
            roots: Some(vec!["CPU0".into()]),
            sites,
            paths: Vec::new(),
        },
        &Limits {
            any: 2_048,
            interrupt: 512,
            interrupts: &["hart0-P3".to_owned()],
        },
    )
}

#[test]
fn a_copy_an_interrupt_stack_reaches_is_held_to_its_own_limit() {
    let error = held_to_limits(vec![
        recorded_site("level::moved", Some(513), &["CPU0", "hart0-P3"]),
        recorded_site("level::kept", Some(512), &["hart0-P3"]),
        recorded_site("task::moved", Some(2_048), &["CPU0"]),
    ])
    .expect_err("the level's copy is above its limit")
    .to_string();
    assert!(
        error.contains(
            "513 bytes in level::moved at 0x50000010, above 512 (`max_interrupt_copy_bytes`), \
             reached from CPU0, hart0-P3"
        ),
        "{error}"
    );
    assert!(!error.contains("level::kept"), "{error}");
    assert!(!error.contains("task::moved"), "{error}");
}

#[test]
fn a_copy_above_the_limit_in_a_reached_function_is_refused_by_its_name_size_and_source() {
    let error = held_to_limits(vec![
        recorded_site("library::place", Some(2_049), &["CPU0", "T1"]),
        recorded_site("library::frame", Some(2_048), &["CPU0"]),
        recorded_site("image::start", Some(4_188), &["CPU0"]),
    ])
    .expect_err("two are above the limit")
    .to_string();
    let first = error.find("4188 bytes in image::start").expect(&error);
    let second = error
        .find(
            "2049 bytes in library::place at 0x50000010, above 2048 (`max_copy_bytes`), \
             reached from CPU0, T1",
        )
        .expect(&error);
    assert!(first < second, "largest first: {error}");
    assert!(error.contains("library.rs:7 <- image.rs:3"), "{error}");
    assert!(!error.contains("library::frame"), "{error}");
}

#[test]
fn a_copy_no_root_reaches_or_of_an_unknown_size_is_not_refused() {
    assert!(
        held_to_limits(vec![
            recorded_site("library::unreached", Some(9_000), &[]),
            recorded_site("library::variable", None, &["CPU0"]),
        ])
        .is_ok()
    );
}
