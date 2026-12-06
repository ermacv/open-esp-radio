//! The budget sweep of the stack analysis and of the trap proof with the
//! analysis it admits: each run on a fixture at every limit of a swept set.
//! The full cost `C` is what an unlimited run spent; under a limit below it
//! the run ends with the limit's refusal and never an answer, and at a
//! limit of `C` or more it is the unlimited answer, equal in every field.
//! They are reached through `analyze_limited` and
//! `prove_and_analyze_limited` alone.

use super::trap_semantics_tests::fixture as traps_fixture;
use super::{analyze_limited, fixture, prove_and_analyze_limited};
use crate::TrapSemantics;
use oer_tools_analysis_riscv_model::ErrorCode;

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

#[test]
fn the_swept_limits_are_every_limit_or_the_ends_and_the_powers_between() {
    assert_eq!(swept(3), [0, 1, 2, 3]);
    let large = swept(10_000);
    assert_eq!(large[..3], [0, 1, 2]);
    assert!(large.contains(&255) && !large.contains(&257));
    assert!(large.contains(&256) && large.contains(&8_192));
    assert_eq!(large[large.len() - 2..], [9_999, 10_000]);
}

#[test]
fn the_stack_analysis_is_refused_below_its_cost_and_whole_from_it() {
    let elf = fixture("audit-program");
    let (full, cost) = analyze_limited(&elf, u64::MAX);
    let answer = format!("{:?}", full.expect("the unlimited analysis"));
    for limit in swept(cost) {
        let (analysis, _) = analyze_limited(&elf, limit);
        match analysis {
            Err(error) if limit < cost => assert_eq!(
                error.code,
                ErrorCode::ResourceLimited,
                "at {limit} of {cost}: {error:?}"
            ),
            Ok(analysis) if limit < cost => {
                panic!("at {limit} of {cost}, an answer: {analysis:?}")
            }
            Ok(analysis) => assert_eq!(format!("{analysis:?}"), answer, "at {limit} of {cost}"),
            Err(error) => panic!("at {limit} of {cost}, refused: {error:?}"),
        }
    }
    // The full cost, for the pull request's table.
    println!("stack analysis: C = {cost}");
}

#[test]
fn the_trap_proof_and_its_analysis_are_refused_below_their_cost_and_whole_from_it() {
    // Two harts whose handlers loop for ever: the proof holds, and the
    // analysis runs at terminal trap semantics.
    let forever = &[0x0000_006f][..];
    let (elf, entries) = traps_fixture(&[forever, forever], true);
    let (full, cost) = prove_and_analyze_limited(&elf, &entries, u64::MAX);
    let (fact, analysis) = full.expect("the unlimited proof and analysis");
    assert_eq!(fact.semantics, TrapSemantics::Terminal);
    assert_eq!(analysis.traps, TrapSemantics::Terminal);
    let answer = format!("{:?}", (fact, analysis));
    for limit in swept(cost) {
        let (proved, _) = prove_and_analyze_limited(&elf, &entries, limit);
        match proved {
            Err(error) if limit < cost => assert_eq!(
                error.code,
                ErrorCode::ResourceLimited,
                "at {limit} of {cost}: {error:?}"
            ),
            Ok(proved) if limit < cost => {
                panic!("at {limit} of {cost}, an answer: {proved:?}")
            }
            Ok(proved) => assert_eq!(format!("{proved:?}"), answer, "at {limit} of {cost}"),
            Err(error) => panic!("at {limit} of {cost}, refused: {error:?}"),
        }
    }
    // The full cost, for the pull request's table.
    println!("trap proof and terminal analysis: C = {cost}");
}
