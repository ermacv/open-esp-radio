//! The PHY's one fault: a procedure that did not end. Which wait ran out
//! or was refused, and on what transaction, is the diagnostic record's
//! ([`crate::record::PhyRecord`]).

/// A procedure that did not end: its hardware did not answer within the
/// procedure's bound, answered outside what the procedure admits, or a
/// wait was refused. The cause, the transaction and the site are the
/// record's ([`crate::record::PhyRecord`]), written where it happened.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyFault;

/// A take-down of plain writes meets no fault.
impl From<core::convert::Infallible> for PhyFault {
    fn from(never: core::convert::Infallible) -> Self {
        match never {}
    }
}
