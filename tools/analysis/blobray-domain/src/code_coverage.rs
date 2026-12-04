//! Vendor code coverage of the root closures that executions exercise.
use crate::*;

/// Upper bound of distinct functions in one closure report.
pub const MAX_CLOSURE_FUNCTIONS: usize = 4096;
/// Upper bound of decoded instructions over one closure report.
pub const MAX_CLOSURE_INSTRUCTIONS: usize = 1 << 20;

/// Statically reachable code of one function entry: its basic blocks and
/// conditional branches, and the boundaries where the closure stops.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClosureFunction {
    pub entry: u32,
    /// Decoded code as merged half-open `[start, end)` address ranges.
    pub code: Vec<[u32; 2]>,
    /// Basic-block leaders, ascending.
    pub blocks: Vec<u32>,
    /// Conditional branch sites, ascending.
    pub branches: Vec<u32>,
    /// Direct and resolved callees, including tail transfers, ascending.
    pub callees: Vec<u32>,
    /// Transfer sites whose target is a declared boundary (call model, FIFO
    /// service binding or execution goal); the closure does not enter it.
    pub modeled: Vec<u32>,
    /// Indirect transfer sites without a statically known target, and direct
    /// transfers leaving the executable captured code.
    pub unresolved: Vec<u32>,
    /// Indirect transfer sites without a statically known target that the
    /// closure follows only to their executed targets: targets no execution
    /// reached, such as the other arms of a jump table, stay outside it.
    pub followed: Vec<u32>,
    /// Instructions the decoder does not support.
    pub gaps: Vec<u32>,
}
