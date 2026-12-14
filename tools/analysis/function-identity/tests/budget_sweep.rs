//! The budget sweep of the correspondence: run on a fixture of this file at
//! every limit of a swept set. The full cost `C` is what an unlimited run
//! spent; under a limit below it the run ends with the limit's refusal and
//! never an answer, and at a limit of `C` or more it gives the unlimited
//! answer, equal in every field.
//!
//! The correspondence is reached through `support/budget.rs`, which holds
//! the charge and the signature; this file names neither.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a test may panic"
)]

mod support;

use oer_tools_analysis_function_identity::correspond::Names;
use oer_tools_analysis_function_identity::fingerprint::Function;
use oer_tools_analysis_riscv_program::code::Code;
use support::budget::{self, Ran, Refused};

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
fn sweep(name: &str, run: impl Fn(u64) -> Ran) -> String {
    let full = run(u64::MAX);
    let cost = full.spent;
    let Ok(answer) = full.answer else {
        panic!("{name}: the unlimited run is refused");
    };
    for limit in swept(cost) {
        let ran = run(limit);
        if limit < cost {
            assert_eq!(ran.answer, Err(Refused), "{name}: at {limit} of {cost}");
        } else {
            assert_eq!(
                ran.answer,
                Ok(answer.clone()),
                "{name}: at {limit} of {cost}"
            );
        }
    }
    format!("{name}: C = {cost}")
}

/// A function of `name` in member `member` at symbol `symbol`, one
/// four-byte instruction per token.
fn function(member: &str, symbol: usize, name: &str, tokens: &[u32]) -> Function {
    let bytes: Vec<u8> = tokens
        .iter()
        .flat_map(|token| ((token << 7) | 0x13).to_le_bytes())
        .collect();
    Function::of(&Code {
        member: member.into(),
        symbol: oer_tools_analysis_elf::SymbolIndex::new(symbol),
        name,
        bytes: &bytes,
        sites: vec![],
    })
    .unwrap()
}

/// Two revisions whose functions pair by name, by member and name, by a
/// demangled name, by body, by similarity, and some not at all.
fn revisions() -> (Vec<Function>, Vec<Function>) {
    let similar: Vec<u32> = (1..=30).collect();
    let mut changed = similar.clone();
    changed[29] = 99;
    let left = vec![
        function("a.o", 1, "kept", &[1, 2, 3, 4]),
        function("a.o", 2, "local", &[5, 6, 7, 8]),
        function("b.o", 2, "local", &[9, 10, 11, 12]),
        function(
            "a.o",
            3,
            "_ZN3foo4init17h0123456789abcdefE",
            &[13, 14, 15, 16],
        ),
        function("a.o", 4, "moved", &[40, 41, 42, 43, 44, 45]),
        function("a.o", 5, "grown", &similar),
        function("a.o", 6, "f", &[50, 51, 52, 53]),
        function("a.o", 7, "gone", &[60, 61, 62]),
    ];
    let right = vec![
        function("a.o", 1, "kept", &[1, 2, 3, 5]),
        function("a.o", 2, "local", &[5, 6, 7, 9]),
        function("b.o", 2, "local", &[9, 10, 11, 13]),
        function(
            "a.o",
            3,
            "_ZN3foo4init17hfedcba9876543210E",
            &[13, 14, 15, 17],
        ),
        function("a.o", 4, "renamed", &[40, 41, 42, 43, 44, 45]),
        function("a.o", 5, "regrown", &changed),
        function("a.o", 6, "f", &[50, 51, 52, 54]),
        function("a.o", 7, "f", &[50, 51, 52, 55]),
        function("a.o", 8, "new", &[70, 71, 72]),
    ];
    (left, right)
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
fn a_correspondence_is_refused_below_its_cost_and_whole_from_it() {
    let (left, right) = revisions();
    println!(
        "{}",
        sweep("correspondence by symbols", |limit| {
            budget::correspondence(&left, &right, Names::Symbols, limit)
        })
    );
    println!(
        "{}",
        sweep("correspondence by symbols, then demangled names", |limit| {
            budget::correspondence(&left, &right, Names::SymbolsThenDemangled, limit)
        })
    );
}
