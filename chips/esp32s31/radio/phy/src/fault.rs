//! The PHY's one fault type: a variant a cause of its hardware. Which wait
//! ran out, and on what transaction, is the diagnostic record's
//! ([`crate::record::PhyRecord`]).

/// A procedure that did not end: its hardware did not answer within the
/// procedure's bound, or answered outside what the procedure admits. The
/// cause, the transaction and the site are the record's
/// ([`crate::record::PhyRecord`]), written where the wait ran out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyFault;

/// A take-down of plain writes meets no fault.
impl From<core::convert::Infallible> for PhyFault {
    fn from(never: core::convert::Infallible) -> Self {
        match never {}
    }
}
