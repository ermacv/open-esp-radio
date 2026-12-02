//! The PHY's one fault type: a variant a cause of its hardware. Which wait
//! ran out, and on what transaction, is the diagnostic record's
//! ([`crate::record::PhyRecord`]).

/// A procedure that did not end because its hardware did not answer
/// within the procedure's bound.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyFault {
    /// An analog-bus transaction's host stayed busy past its window.
    AnalogBus,
    /// A PBUS force test stayed busy past its window.
    Pbus,
}
