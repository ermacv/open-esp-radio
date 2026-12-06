//! The correspondence run under a limit of work: what it answered or
//! refused, and what it spent. The charge and the correspondence's
//! signature are this file's; the budget sweep (`tests/budget_sweep.rs`)
//! names neither.

use oer_tools_analysis_function_identity::correspond::{Names, Policy, correlate};
use oer_tools_analysis_function_identity::fingerprint::Function;

/// The limit's refusal: the work it was asked for went past it.
#[derive(Debug, Eq, PartialEq)]
pub struct Refused;

/// What one run ended with, the answer as printed, and the work it spent.
pub struct Ran {
    pub answer: Result<String, Refused>,
    pub spent: u64,
}

/// The correspondence of `left` and `right` under `limit` units of work.
pub fn correspondence(left: &[Function], right: &[Function], names: Names, limit: u64) -> Ran {
    let mut spent = 0_u64;
    let answer = correlate(left, right, names, Policy::default(), &mut |units| {
        let after = spent.saturating_add(units);
        if after > limit {
            return Err(Refused);
        }
        spent = after;
        Ok(())
    })
    .map(|correspondence| format!("{correspondence:?}"));
    Ran { answer, spent }
}
