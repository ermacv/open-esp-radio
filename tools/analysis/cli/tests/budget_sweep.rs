//! The budget sweep: every Blobray operation that takes a run control, run
//! on a fixture of this file at every limit of a swept set. The full cost
//! `C` is what an unlimited run spent; under a limit below it the run ends
//! with the limit's refusal and never an answer, and at a limit of `C` or
//! more it gives the unlimited answer, equal in every field.
//!
//! The operations are reached through `support/budget.rs`, which holds the
//! control, the working memory and the signatures; this file names none of
//! them.
#![cfg_attr(
    test,
    allow(
        clippy::allow_attributes,
        clippy::allow_attributes_without_reason,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
#![cfg_attr(
    test,
    expect(
        clippy::cast_possible_truncation,
        reason = "test code: a cast or a dropped result in a test loses no product's value"
    )
)]
#![cfg(target_os = "linux")]
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a test may panic"
)]

#[allow(dead_code, reason = "each test reads a part of the support")]
mod support;

use std::fmt::Debug;
use std::num::NonZeroUsize;

use object::{
    Architecture, BinaryFormat, Endianness, RelocationFlags, SectionKind, SymbolFlags, SymbolKind,
    SymbolScope,
    write::{Object, Relocation, Symbol, SymbolSection},
};
use oer_tools_analysis_blobray_application::{
    in_process::Executable,
    library::Assumptions,
    names::{Held, Named},
};
use oer_tools_analysis_blobray_domain::{DataRequest, DataSelector, ImageRegion};
use oer_tools_analysis_riscv_model::ErrorCode;
use support::budget::{self, Ran};

/// Every limit up to `cost` where it is at most this; otherwise the ends
/// and the powers of two between.
const EVERY_LIMIT_UP_TO: u64 = 4_096;
/// The limits swept at each end of a larger cost.
const ENDS: u64 = 256;

/// The limits swept for a full cost of `cost`, in ascending order.
fn swept(cost: u64) -> Vec<u64> {
    if cost <= EVERY_LIMIT_UP_TO {
        return (0..=cost).collect();
    }
    let mut limits: Vec<u64> = (0..ENDS).collect();
    limits.extend(
        (0..u64::BITS)
            .map(|bit| 1u64 << bit)
            .filter(|power| (ENDS..=cost - ENDS).contains(power)),
    );
    limits.extend(cost - ENDS + 1..=cost);
    limits
}

/// Sweep `run` over its limits: the cost of its unlimited run is returned,
/// as the line the test prints for the pull request's table.
fn sweep<T: Debug>(name: &str, run: impl Fn(u64) -> Ran<T>) -> String {
    let full = run(u64::MAX);
    let cost = full.spent;
    let answer = match full.answer {
        Ok(answer) => format!("{answer:?}"),
        Err(error) => panic!("{name}: the unlimited run is refused: {error:?}"),
    };
    for limit in swept(cost) {
        let ran = run(limit);
        if limit < cost {
            match ran.answer {
                Err(error) if error.code == ErrorCode::ResourceLimited => {}
                Err(error) => panic!("{name}: at {limit} of {cost}, another refusal: {error:?}"),
                Ok(answer) => {
                    panic!("{name}: at {limit} of {cost}, an answer: {answer:?}")
                }
            }
        } else {
            match ran.answer {
                Ok(limited) => assert_eq!(
                    format!("{limited:?}"),
                    answer,
                    "{name}: at {limit} of {cost}"
                ),
                Err(error) => panic!("{name}: at {limit} of {cost}, refused: {error:?}"),
            }
        }
    }
    format!("{name}: C = {cost}")
}

fn symbol(name: &[u8], section: SymbolSection, size: u64, kind: SymbolKind) -> Symbol {
    Symbol {
        name: name.into(),
        value: 0,
        size,
        kind,
        scope: SymbolScope::Linkage,
        weak: false,
        section,
        flags: SymbolFlags::None,
    }
}

/// `entry`: `lui a5, %hi(table); lw a0, %lo(table)(a5); ret`, beside a
/// read-only `table` and a string section of two strings.
fn strings_object() -> Vec<u8> {
    let words: [u32; 3] = [0x0000_07b7, 0x0007_a503, 0x0000_8067];
    let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    let mut object = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = object.add_section(Vec::new(), b".text.entry".to_vec(), SectionKind::Text);
    object.append_section_data(text, &code, 4);
    object.add_symbol(symbol(
        b"entry",
        SymbolSection::Section(text),
        code.len() as u64,
        SymbolKind::Text,
    ));
    let rodata = object.add_section(
        Vec::new(),
        b".rodata.table".to_vec(),
        SectionKind::ReadOnlyData,
    );
    object.append_section_data(rodata, &[1, 2, 3, 4, 5, 6, 7, 8], 4);
    let table = object.add_symbol(symbol(
        b"table",
        SymbolSection::Section(rodata),
        8,
        SymbolKind::Data,
    ));
    let strings = object.add_section(
        Vec::new(),
        b".rodata.str1.1".to_vec(),
        SectionKind::ReadOnlyString,
    );
    object.append_section_data(strings, b"first string\0second string\0", 1);
    for (offset, kind) in [
        (0, object::elf::R_RISCV_HI20),
        (4, object::elf::R_RISCV_LO12_I),
    ] {
        object
            .add_relocation(
                text,
                Relocation {
                    offset,
                    symbol: table,
                    addend: 0,
                    flags: RelocationFlags::Elf { r_type: kind },
                },
            )
            .unwrap();
    }
    object.write().unwrap()
}

/// A library of the call-results fixture, an object of register accesses
/// and the strings object.
fn library() -> Executable {
    support::synthetic(support::archive(
        &[
            (
                b"calls.o",
                include_bytes!("fixtures/call_results.o").as_slice(),
            ),
            (
                b"sinks.o",
                include_bytes!("fixtures/exact_sinks_01.o").as_slice(),
            ),
            (b"strings.o", &strings_object()),
        ],
        false,
    ))
}

/// The same library without the register accesses: what `mmio-diff`
/// compares the library with.
fn older_library() -> Executable {
    support::synthetic(support::archive(
        &[
            (
                b"calls.o",
                include_bytes!("fixtures/call_results.o").as_slice(),
            ),
            (b"strings.o", &strings_object()),
        ],
        false,
    ))
}

/// A linked image.
fn image() -> Executable {
    support::synthetic(include_bytes!("fixtures/linked_rom.elf").as_slice())
}

/// Call summaries over the libraries, whose synthetic members declare no
/// architecture.
fn summaries() -> Assumptions<'static> {
    Assumptions {
        symbolic_stores: true,
        call_summaries: true,
        ..Assumptions::default()
    }
}
#[test]
fn the_swept_limits_are_every_limit_or_the_ends_and_the_powers_between() {
    assert_eq!(swept(3), [0, 1, 2, 3]);
    assert_eq!(swept(EVERY_LIMIT_UP_TO).len(), 4_097);
    let large = swept(10_000);
    assert_eq!(large[..3], [0, 1, 2]);
    assert!(large.contains(&255) && !large.contains(&257));
    assert!(large.contains(&256) && large.contains(&8_192));
    assert_eq!(large[large.len() - 2..], [9_999, 10_000]);
    assert!(large.contains(&(10_000 - 255)) && !large.contains(&(10_000 - 256)));
}

#[test]
fn an_inventory_is_refused_below_its_cost_and_whole_from_it() {
    println!(
        "{}",
        sweep("inventory of a library", |limit| {
            budget::inventory(&library(), limit)
        })
    );
    println!(
        "{}",
        sweep("inventory of an image", |limit| {
            budget::inventory(&image(), limit)
        })
    );
}

#[test]
fn an_image_s_symbols_are_refused_below_their_cost_and_whole_from_it() {
    println!(
        "{}",
        sweep("image symbols", |limit| {
            budget::image_symbols(&image(), limit)
        })
    );
}

#[test]
fn a_data_export_is_refused_below_its_cost_and_whole_from_it() {
    let library = library();
    let inventory = budget::inventory(&library, u64::MAX).answer.unwrap();
    let object = &inventory.objects[2];
    let id = |name: &[u8]| {
        object
            .elf
            .as_ref()
            .unwrap()
            .symbols
            .iter()
            .find(|symbol| symbol.name.as_deref() == Some(name))
            .unwrap()
            .id
            .clone()
    };
    let request = DataRequest {
        object: object.id.clone(),
        symbol: Some(id(b"entry")),
        ranges: vec![DataSelector::Symbol {
            symbol: id(b"table"),
            length: None,
        }],
    };
    let libraries = [library];
    println!(
        "{}",
        sweep("data export", |limit| {
            budget::export(&request, &libraries, limit)
        })
    );
}

#[test]
fn the_string_operations_are_refused_below_their_cost_and_whole_from_it() {
    let libraries = [library()];
    let functions = ["entry".to_owned()];
    println!(
        "{}",
        sweep("string sections", |limit| {
            budget::string_sections(&libraries, &functions, limit)
        })
    );
    let minimum = NonZeroUsize::new(4).unwrap();
    println!(
        "{}",
        sweep("string rows", |limit| {
            budget::string_rows(&libraries, None, minimum, limit)
        })
    );
    let inventory = budget::inventory(&libraries[0], u64::MAX).answer.unwrap();
    let object = &inventory.objects[2];
    let section = object
        .elf
        .as_ref()
        .unwrap()
        .sections
        .iter()
        .find(|section| section.name.as_deref() == Some(b".rodata.str1.1".as_slice()))
        .unwrap();
    println!(
        "{}",
        sweep("section bytes", |limit| {
            budget::section_bytes(&object.id, section, &libraries, limit)
        })
    );
}

#[test]
fn a_refusal_of_absent_names_is_refused_below_its_cost_and_whole_from_it() {
    let libraries = [library()];
    let options = [
        Named {
            option: "--function",
            held: Held::Function,
            names: vec!["entry".to_owned(), "masked_result".to_owned()],
        },
        Named {
            option: "--call-results",
            held: Held::Symbol,
            names: vec!["read_word".to_owned()],
        },
    ];
    println!(
        "{}",
        sweep("absent names", |limit| {
            budget::refuse_absent(&libraries, &options, limit)
        })
    );
}

#[test]
fn a_library_analysis_is_refused_below_its_cost_and_whole_from_it() {
    let libraries = [library()];
    println!(
        "{}",
        sweep("library analysis", |limit| {
            budget::analyze_library(
                &libraries,
                Assumptions {
                    ..Assumptions::default()
                },
                limit,
            )
        })
    );
    println!(
        "{}",
        sweep("library analysis with call summaries", |limit| {
            budget::analyze_library(&libraries, summaries(), limit)
        })
    );
}

#[test]
fn register_accesses_are_refused_below_their_cost_and_whole_from_it() {
    let libraries = [library()];
    println!(
        "{}",
        sweep("register accesses", |limit| {
            budget::register_accesses(&libraries, summaries(), &[], limit)
        })
    );
}

#[test]
fn the_queries_are_refused_below_their_cost_and_whole_from_it() {
    let libraries = [library()];
    println!(
        "{}",
        sweep("field accesses", |limit| {
            budget::field_accesses(
                &libraries,
                summaries(),
                oer_portable_address_space::Displacement::new(0),
                None,
                limit,
            )
        })
    );
    let callees = ["read_word".to_owned()];
    println!(
        "{}",
        sweep("call arguments", |limit| {
            budget::call_arguments(&libraries, summaries(), &callees, limit)
        })
    );
    println!(
        "{}",
        sweep("callers", |limit| {
            budget::callers(&libraries, summaries(), &callees, limit)
        })
    );
}

#[test]
fn a_comparison_of_two_libraries_is_refused_below_its_cost_and_whole_from_it() {
    // Every address: the comparison asks for at least one window.
    let every = [ImageRegion {
        start: 0,
        length: 1 << 32,
    }];
    let old = [older_library()];
    let new = [library()];
    println!(
        "{}",
        sweep("mmio diff", |limit| {
            budget::mmio_diff(&old, &new, summaries(), &every, limit)
        })
    );
}
