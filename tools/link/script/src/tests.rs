use alloc::{string::ToString, vec, vec::Vec};

use crate::*;

/// What `result` refused, if it did.
fn refusal<T>(result: Result<T, Error>) -> Option<Refusal> {
    result.err().map(|error| error.refusal().clone())
}

fn source(fact: &str) -> Source {
    Source::new(fact, "facts.toml")
}

fn region(name: &str, origin: u64, access: Access, properties: &[&str]) -> Region {
    Region {
        name: name.into(),
        origin,
        length: 0x1000,
        access,
        properties: properties.iter().map(ToString::to_string).collect(),
        source: source(&alloc::format!("region {name}")),
    }
}

fn need(access: Access, present: &[&str], absent: &[&str]) -> Requirement {
    Requirement {
        access,
        present: present.iter().map(ToString::to_string).collect(),
        absent: absent.iter().map(ToString::to_string).collect(),
        source: source("the consumer's requirement"),
    }
}

fn output(name: &str, region: &str, place: Place, contents: Contents) -> Output {
    Output {
        name: name.into(),
        region: region.into(),
        place,
        contents,
        align: Vec::new(),
        body: vec![Statement::Inputs(vec![
            name.into(),
            alloc::format!("{name}.*"),
        ])],
        requirement: need(Access::R, &[], &[]),
        source: source(&alloc::format!("row {name}")),
    }
}

fn step() -> Expr {
    Expr::Number(4)
}

fn block(entries: Vec<Output>) -> Item {
    Item::Sections(Sections {
        entries: entries
            .into_iter()
            .map(|output| Entry::Output(alloc::boxed::Box::new(output)))
            .collect(),
        insert: None,
    })
}

/// A load region, a fast region, a copied range of two members and what
/// follows it in both regions.
fn entry() -> Script {
    let mut text = output(
        "fast.text",
        "FAST",
        Place::Follows,
        Contents::Copied {
            into: "LOAD".into(),
            step: step(),
        },
    );
    text.align = vec![Expr::symbol("VECTOR_ALIGNMENT")];
    Script {
        header: "rendered by the tests".into(),
        kind: Kind::Entry,
        items: vec![
            Item::Directive(Directive::Entry("start".into()), source("the entry")),
            Item::Memory(vec![
                region("LOAD", 0x4000_0000, Access::Rwx, &[]),
                region("FAST", 0x2000_0000, Access::Rwx, &["dma"]),
            ]),
            block(vec![
                output("header", "LOAD", Place::Origin, Contents::InPlace),
                text,
                output(
                    "fast.end",
                    "FAST",
                    Place::Follows,
                    Contents::Continues(Range::Copied),
                ),
                output("fast.bss", "FAST", Place::Follows, Contents::Zeroed),
                output("text", "LOAD", Place::Follows, Contents::InPlace),
            ]),
            Item::Assert(Assert {
                condition: Expr::end("text").le(Expr::region_end("LOAD")),
                message: "the code fits".into(),
                source: source("the load region's end"),
            }),
        ],
    }
}

#[test]
fn a_copied_range_and_what_follows_it_take_derived_addresses() {
    let text = render(&entry()).unwrap();
    // The opening member: after the region's origin on its alignments and
    // its inputs', loaded after the header on the copy's step.
    assert!(text.contains(
        "fast.text ALIGN(ORIGIN(FAST), MAX(VECTOR_ALIGNMENT, ALIGNOF(fast.text))) : AT(ALIGN((ADDR(header) + SIZEOF(header)), 4))\n"
    ), "{text}");
    // The later member takes the location counter and the range's offset.
    assert!(text.contains("  fast.end :\n"), "{text}");
    // Zeroed memory after the range names its own load address.
    assert!(text.contains(
        "fast.bss ALIGN((ADDR(fast.end) + SIZEOF(fast.end)), ALIGNOF(fast.bss)) (NOLOAD) : AT(ALIGN((ADDR(fast.end) + SIZEOF(fast.end)), ALIGNOF(fast.bss)))\n"
    ), "{text}");
    // Code in the load region follows the range's load image.
    assert!(
        text.contains("text ALIGN((LOADADDR(fast.end) + SIZEOF(fast.end)), ALIGNOF(text)) :\n"),
        "{text}"
    );
    assert!(text.contains("  } > FAST\n"));
    assert!(text.contains("  FAST (RWX) : ORIGIN = 0x20000000, LENGTH = 0x1000\n"));
    assert!(text.contains(
        "ASSERT(((ADDR(text) + SIZEOF(text)) <= (ORIGIN(LOAD) + LENGTH(LOAD))), \"the code fits\");"
    ));
}

#[test]
fn every_row_names_its_fact_and_file() {
    let text = render(&entry()).unwrap();
    for fact in [
        "row fast.text",
        "region FAST",
        "the entry",
        "the load region's end",
    ] {
        assert!(
            text.contains(&alloc::format!("/* {fact} (facts.toml) */")),
            "{fact}"
        );
    }
    assert!(text.starts_with("/* rendered by the tests */\n"));
}

#[test]
fn an_entry_ends_with_the_fixed_part_and_a_part_does_not() {
    let text = render(&entry()).unwrap();
    assert!(text.contains("/DISCARD/ : { *(.debug_aranges); }"));
    assert!(text.contains(".stack_sizes 0 (INFO) : { *(.stack_sizes) }"));
    assert!(text.contains(".debug_info 0 : { *(.debug_info) }"));
    let mut part = entry();
    part.kind = Kind::Part;
    assert!(!render(&part).unwrap().contains(".debug_info"));
}

#[test]
fn the_link_of_an_entry_meets_every_requirement() {
    check(&[&entry()]).unwrap();
}

fn with_requirement(requirement: Requirement) -> Script {
    let mut script = entry();
    if let Some(Item::Sections(block)) = script.items.get_mut(2)
        && let Some(Entry::Output(bss)) = block.entries.get_mut(3)
    {
        bss.requirement = requirement;
    }
    script
}

#[test]
fn a_region_that_does_not_meet_a_requirement_is_refused_by_both_facts() {
    for (requirement, missing) in [
        (need(Access::Rwx, &["retained"], &[]), "`retained`"),
        (need(Access::Rw, &[], &["dma"]), "no `dma`"),
    ] {
        let error = check(&[&with_requirement(requirement)]).unwrap_err();
        let Refusal::Unmet {
            section,
            region,
            missing: found,
            ..
        } = error.refusal()
        else {
            panic!("{error:?}");
        };
        assert_eq!(
            (section.as_str(), region.as_str(), found.as_str()),
            ("fast.bss", "FAST", missing)
        );
        let text = error.to_string();
        assert!(
            text.contains("the consumer's requirement") && text.contains("region FAST"),
            "{text}"
        );
    }
    check(&[&with_requirement(need(Access::Rw, &["dma"], &[]))]).unwrap();
}

#[test]
fn access_is_granted_by_what_a_region_allows() {
    let script = |access| {
        let mut script = entry();
        if let Some(Item::Memory(regions)) = script.items.get_mut(1)
            && let Some(load) = regions.first_mut()
        {
            load.access = access;
        }
        if let Some(Item::Sections(block)) = script.items.get_mut(2)
            && let Some(Entry::Output(text)) = block.entries.get_mut(4)
        {
            text.requirement = need(Access::Rx, &[], &[]);
        }
        script
    };
    assert!(matches!(
        refusal(check(&[&script(Access::Rw)])),
        Some(Refusal::Unmet { .. })
    ));
    check(&[&script(Access::Rx)]).unwrap();
}

#[test]
fn a_name_or_a_pattern_given_twice_is_refused() {
    let mut twice = entry();
    if let Some(Item::Sections(block)) = twice.items.get_mut(2) {
        block
            .entries
            .push(Entry::Output(alloc::boxed::Box::new(output(
                "header",
                "LOAD",
                Place::Follows,
                Contents::InPlace,
            ))));
    }
    assert!(matches!(
        refusal(render(&twice)),
        Some(Refusal::Duplicate { .. })
    ));
    let mut pattern = entry();
    if let Some(Item::Sections(block)) = pattern.items.get_mut(2)
        && let Some(Entry::Output(text)) = block.entries.get_mut(4)
    {
        text.body.push(Statement::Inputs(vec!["header".into()]));
    }
    assert!(matches!(
        refusal(render(&pattern)),
        Some(Refusal::Placed { .. })
    ));
    // Across the scripts of one link.
    let mut other = entry();
    other.items.retain(|item| matches!(item, Item::Memory(_)));
    assert!(matches!(
        refusal(check(&[&entry(), &other])),
        Some(Refusal::Duplicate { .. })
    ));
}

#[test]
fn a_range_member_or_a_place_its_order_does_not_allow_is_refused() {
    let order = |entries| Script {
        header: "h".into(),
        kind: Kind::Part,
        items: vec![block(entries)],
    };
    for entries in [
        // A later member with no range before it.
        vec![output(
            "a",
            "FAST",
            Place::Follows,
            Contents::Continues(Range::Copied),
        )],
        // A later member of a range in another region.
        vec![
            output(
                "a",
                "LOAD",
                Place::Follows,
                Contents::Copied {
                    into: "FAST".into(),
                    step: step(),
                },
            ),
            output(
                "b",
                "FAST",
                Place::Follows,
                Contents::Continues(Range::Copied),
            ),
        ],
        // A later member at a fixed place.
        vec![
            output(
                "a",
                "FAST",
                Place::Follows,
                Contents::Copied {
                    into: "LOAD".into(),
                    step: step(),
                },
            ),
            output(
                "b",
                "FAST",
                Place::Origin,
                Contents::Continues(Range::Copied),
            ),
        ],
        // A copy into its own region.
        vec![output(
            "a",
            "FAST",
            Place::Follows,
            Contents::Copied {
                into: "FAST".into(),
                step: step(),
            },
        )],
    ] {
        assert!(matches!(
            refusal(render(&order(entries))),
            Some(Refusal::Order { .. })
        ));
    }
    let mut fixed = output(
        "a",
        "FAST",
        Place::At(Expr::Number(0x2000_0100)),
        Contents::Zeroed,
    );
    fixed.align = vec![Expr::Number(16)];
    assert!(matches!(
        refusal(render(&order(vec![fixed]))),
        Some(Refusal::Order { .. })
    ));
}

fn inserted(insert: Insert, contents: Contents) -> Script {
    Script {
        header: "the image's".into(),
        kind: Kind::Part,
        items: vec![Item::Sections(Sections {
            entries: vec![Entry::Output(alloc::boxed::Box::new(output(
                "fast.level",
                "FAST",
                Place::Follows,
                contents,
            )))],
            insert: Some(insert),
        })],
    }
}

#[test]
fn an_inserted_block_lies_inside_a_copied_range_of_its_anchors_script() {
    let after = inserted(
        Insert::After("fast.text".into()),
        Contents::Continues(Range::Copied),
    );
    check(&[&entry(), &after]).unwrap();
    let text = render(&after).unwrap();
    assert!(
        text.contains("  fast.level :\n") && text.ends_with("} INSERT AFTER fast.text;\n"),
        "{text}"
    );
    check(&[
        &entry(),
        &inserted(
            Insert::Before("fast.end".into()),
            Contents::Continues(Range::Copied),
        ),
    ])
    .unwrap();
    // After the closing member, before the opening one, outside any range.
    for anchor in [
        Insert::After("fast.end".into()),
        Insert::Before("fast.text".into()),
        Insert::After("text".into()),
    ] {
        assert!(
            matches!(
                refusal(check(&[
                    &entry(),
                    &inserted(anchor.clone(), Contents::Continues(Range::Copied))
                ])),
                Some(Refusal::Order { .. })
            ),
            "{anchor:?}"
        );
    }
    assert!(matches!(
        refusal(check(&[
            &entry(),
            &inserted(
                Insert::After("missing".into()),
                Contents::Continues(Range::Copied)
            )
        ])),
        Some(Refusal::UnknownSection { .. })
    ));
    assert!(matches!(
        refusal(render(&inserted(
            Insert::After("fast.text".into()),
            Contents::InPlace
        ))),
        Some(Refusal::Order { .. })
    ));
}

#[test]
fn a_name_no_script_defines_is_refused() {
    let mut script = entry();
    script.items.push(Item::Assert(Assert {
        condition: Expr::size("missing").eq(Expr::Number(0)),
        message: "m".into(),
        source: source("a check"),
    }));
    assert!(matches!(
        refusal(check(&[&script])),
        Some(Refusal::UnknownSection { .. })
    ));
    let mut script = entry();
    script.items.push(Item::Symbol(Symbol {
        name: "END".into(),
        value: Expr::region_end("SLOW"),
        source: source("a symbol"),
    }));
    assert!(matches!(
        refusal(check(&[&script])),
        Some(Refusal::UnknownRegion { .. })
    ));
    let mut script = entry();
    script.items.push(block(vec![output(
        "slow",
        "SLOW",
        Place::Follows,
        Contents::InPlace,
    )]));
    assert!(matches!(
        refusal(check(&[&script])),
        Some(Refusal::UnknownRegion { .. })
    ));
}

#[test]
fn a_source_that_would_end_its_comment_or_a_region_without_bytes_is_refused() {
    let mut script = entry();
    script.items.push(Item::Directive(
        Directive::Extern("x".into()),
        source("a fact */ that ends early"),
    ));
    assert!(matches!(refusal(render(&script)), Some(Refusal::Source(_))));
    let mut empty = entry();
    if let Some(Item::Memory(regions)) = empty.items.get_mut(1)
        && let Some(load) = regions.first_mut()
    {
        load.length = 0;
    }
    assert!(matches!(refusal(render(&empty)), Some(Refusal::Bounds(..))));
}

#[test]
fn expressions_write_every_operation_in_parentheses() {
    let expr = Expr::symbol("A")
        .modulo(Expr::Number(16))
        .eq(Expr::Number(0))
        .choose(
            Expr::Max(vec![Expr::Number(1), Expr::Number(64), Expr::Dot]),
            Expr::Number(0),
        );
    assert_eq!(
        expr.text(),
        "(((A % 0x10) == 0) ? MAX(1, MAX(0x40, .)) : 0)"
    );
}

#[test]
fn a_zeroed_range_continues_on_the_location_counter_and_takes_inserted_members() {
    let mut script = entry();
    if let Some(Item::Sections(block)) = script.items.get_mut(2) {
        block.entries.insert(
            4,
            Entry::Output(alloc::boxed::Box::new(output(
                "fast.bss.end",
                "FAST",
                Place::Follows,
                Contents::Continues(Range::Zeroed),
            ))),
        );
    }
    let text = render(&script).unwrap();
    assert!(text.contains("  fast.bss.end (NOLOAD) :\n"), "{text}");
    let strict = inserted(
        Insert::After("fast.bss".into()),
        Contents::Continues(Range::Zeroed),
    );
    check(&[&script, &strict]).unwrap();
    assert!(
        render(&strict)
            .unwrap()
            .contains("  fast.level (NOLOAD) :\n")
    );
    // A copied member does not continue a zeroed range.
    let copied = inserted(
        Insert::After("fast.bss".into()),
        Contents::Continues(Range::Copied),
    );
    assert!(matches!(
        refusal(check(&[&script, &copied])),
        Some(Refusal::Order { .. })
    ));
}

#[test]
fn a_section_selected_from_one_file_is_written_quoted_and_placed_once() {
    let selected = || Statement::Selected {
        file: "strict.o".into(),
        section: ".text.handler".into(),
    };
    let mut part = inserted(
        Insert::After("fast.text".into()),
        Contents::Continues(Range::Copied),
    );
    if let Some(Item::Sections(block)) = part.items.get_mut(0)
        && let Some(Entry::Output(level)) = block.entries.get_mut(0)
    {
        level.body.push(selected());
    }
    check(&[&entry(), &part]).unwrap();
    let text = render(&part).unwrap();
    assert!(
        text.contains("    \"strict.o\"(\".text.handler\");\n"),
        "{text}"
    );
    if let Some(Item::Sections(block)) = part.items.get_mut(0)
        && let Some(Entry::Output(level)) = block.entries.get_mut(0)
    {
        level.body.push(selected());
    }
    assert!(matches!(
        refusal(render(&part)),
        Some(Refusal::Placed { .. })
    ));
}
